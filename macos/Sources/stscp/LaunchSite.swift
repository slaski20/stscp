// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

import SwiftUI
import AppKit

/// Command-line options that connect the first window to a server (port of `launch.rs`), used by
/// other programs such as stcmd: `open -n -a stscp --args --host=web1 --user=deploy --path=/srv`.
/// There is deliberately no option for a password: it would show up in `ps`.
struct LaunchSite: Equatable {
    var profile: SiteProfile
    var path: String?

    struct Failure: LocalizedError, Equatable {
        let message: String
        var errorDescription: String? { message }
    }

    /// `arguments` without the program name; nil when they name no server. Arguments that do not
    /// start with `--` belong to macOS (such as `-AppleLanguages`) and are skipped.
    static func parse(_ arguments: [String]) throws -> LaunchSite? {
        let options = arguments.filter { $0.hasPrefix("--") }
        if options.isEmpty { return nil }
        var profile = SiteProfile()
        profile.name = ""
        var path: String?
        for option in options {
            if option == "--ask-password" {
                profile.authMethod = .password
                continue
            }
            guard let equals = option.firstIndex(of: "=") else { throw Failure(message: "Unknown option \(option)") }
            let name = String(option[..<equals])
            let value = String(option[option.index(after: equals)...])
            guard !value.isEmpty, value.rangeOfCharacter(from: .controlCharacters) == nil else {
                throw Failure(message: "Invalid value of \(name)")
            }
            switch name {
            case "--host": profile.host = value
            case "--port":
                guard let port = Int(value) else { throw Failure(message: "Invalid value of --port") }
                profile.port = port
            case "--user": profile.username = value
            case "--identity": profile.identityFile = value
            case "--jump": profile.proxyJump = value
            case "--path": path = value
            case "--name": profile.name = value
            default: throw Failure(message: "Unknown option \(name)")
            }
        }
        guard !profile.host.isEmpty else { throw Failure(message: "--host is required") }
        guard !profile.host.hasPrefix("-"), profile.isValid else { throw Failure(message: "Invalid connection settings") }
        if profile.name.isEmpty { profile.name = profile.host }
        return LaunchSite(profile: profile, path: path)
    }

    /// The saved site for this server, so that its settings (AI policy, strict host key) apply,
    /// or a profile that is not saved.
    func resolve(saved: [SiteProfile]) -> SiteProfile {
        var result = saved.first { $0.isSameServer(as: profile) } ?? profile
        if let path {
            result.remotePath = path
            result.reopenFolders = false
        }
        return result
    }

    @MainActor private static var taken = false

    /// The server from this process's command line, once: only the first window connects to it.
    @MainActor static func take() throws -> LaunchSite? {
        if taken { return nil }
        taken = true
        return try parse(Array(CommandLine.arguments.dropFirst()))
    }
}

/// Connects the first window to the server named on the command line; asks for a password that
/// is not known in this session.
struct LaunchSiteConnector: ViewModifier {
    let store: SiteStore
    let connect: (SiteProfile, String?) -> Void

    @State private var asking: SiteProfile?

    func body(content: Content) -> some View {
        content
            .onAppear(perform: open)
            .sheet(item: $asking) { profile in
                SitePasswordView(profile: profile, onConnect: { password in
                    asking = nil
                    connect(profile, password)
                }, onCancel: { asking = nil })
            }
    }

    private func open() {
        do {
            guard let site = try LaunchSite.take() else { return }
            let profile = site.resolve(saved: store.sites)
            if profile.authMethod == .password {
                asking = profile
            } else {
                connect(profile, nil)
            }
        } catch {
            let alert = NSAlert()
            alert.messageText = "Cannot open the connection"
            alert.informativeText = error.localizedDescription
            alert.runModal()
        }
    }
}

/// Asks for the password of a site that is about to be connected without the Site Manager.
struct SitePasswordView: View {
    let profile: SiteProfile
    let onConnect: (String) -> Void
    let onCancel: () -> Void

    @State private var password = ""

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Connect to \(profile.name)").font(.title3.bold())
            Text("Password for \(profile.subtitle). It is kept only in memory until you quit stscp.")
                .fixedSize(horizontal: false, vertical: true)
            SecureField("Password", text: $password)
            HStack {
                Spacer()
                Button("Cancel", action: onCancel)
                    .keyboardShortcut(.cancelAction)
                Button("Connect") { onConnect(password) }
                    .keyboardShortcut(.defaultAction)
                    .disabled(password.isEmpty)
            }
        }
        .padding(20)
        .frame(width: 420)
    }
}
