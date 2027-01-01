// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

import Foundation
import Testing
@testable import stscp

@Suite struct LaunchSiteTests {
    @Test func optionsMakeAProfile() throws {
        #expect(try LaunchSite.parse([]) == nil)
        #expect(try LaunchSite.parse(["-AppleLanguages", "(pl)"]) == nil)
        let site = try #require(try LaunchSite.parse([
            "--host=web1", "--port=2222", "--user=deploy", "--identity=/keys/my key", "--jump=admin@bastion",
            "--path=/srv/a=b", "--name=Shop",
        ]))
        let profile = site.resolve(saved: [])
        #expect(profile.subtitle == "deploy@web1:2222")
        #expect(profile.identityFile == "/keys/my key")
        #expect(profile.jump == "admin@bastion")
        #expect(profile.remotePath == "/srv/a=b")
        #expect(profile.name == "Shop")
        #expect(profile.authMethod == .key)
        let asking = try #require(try LaunchSite.parse(["--host=web1", "--ask-password"]))
        #expect(asking.profile.name == "web1")
        #expect(asking.profile.authMethod == .password)
    }

    @Test(arguments: [
        ["--user=me"], ["--host="], ["--host=-oProxyCommand=x"], ["--host=a b"], ["--host=h", "--user=-x"],
        ["--host=h", "--jump=-x"], ["--host=h", "--port=0"], ["--host=h", "--port=ssh"],
        ["--host=h", "--password=secret"], ["--host"],
    ])
    func rejectsBadOptions(_ arguments: [String]) {
        #expect(throws: LaunchSite.Failure.self) { try LaunchSite.parse(arguments) }
    }

    @Test func usesTheSavedSiteOfTheSameServer() throws {
        var saved = SiteProfile()
        saved.name = "Saved"
        saved.host = "web1"
        saved.username = "me"
        saved.strictHostKey = true
        saved.remotePath = "/var"
        let same = try #require(try LaunchSite.parse(["--host=WEB1", "--user=me", "--name=x"]))
        #expect(same.resolve(saved: [saved]) == saved)
        let other = try #require(try LaunchSite.parse(["--host=web1", "--user=me", "--jump=bastion"]))
        #expect(other.resolve(saved: [saved]).id != saved.id)
        // --path wins over the folder used last time.
        let path = try #require(try LaunchSite.parse(["--host=web1", "--user=me", "--path=/srv"]))
        #expect(path.resolve(saved: [saved]).remotePath == "/srv")
        #expect(!path.resolve(saved: [saved]).reopenFolders)
    }
}
