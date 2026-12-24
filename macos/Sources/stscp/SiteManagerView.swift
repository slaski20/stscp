// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

import SwiftUI
import AppKit

struct SiteManagerView: View {
    @ObservedObject var store: SiteStore
    /// The password is passed only for password sites and is never stored in the profile.
    let onConnect: (SiteProfile, String?) -> Void
    let onClose: () -> Void

    @State private var selectedID: SiteProfile.ID?
    @State private var draft = SiteProfile()
    /// An untouched blank form shown when no site exists; it is not saved until edited.
    @State private var placeholder: SiteProfile?
    /// Kept outside `draft`, so the autosave below can never write it to `sites.json`.
    @State private var password = ""
    @State private var importHosts: ImportRequest?
    @State private var importError: String?
    @State private var query = ""
    /// Folders closed in the list, until stscp quits.
    @State private var collapsed = SiteManagerView.lastCollapsed
    @MainActor private static var lastCollapsed = Set<String>()
    @State private var renamingFolder: FolderRename?
    @State private var folderName = ""
    @FocusState private var searching: Bool

    var body: some View {
        VStack(spacing: 0) {
            Text("Site Manager")
                .font(.title3.bold())
                .padding(12)
            Divider()

            HStack(spacing: 0) {
                sidebar
                Divider()
                detail
            }

            Divider()
            HStack {
                Button("Close", action: onClose)
                    .keyboardShortcut(.cancelAction)
                Spacer()
                Button("Connect") {
                    store.upsert(draft)
                    onConnect(draft, draft.authMethod == .password ? password : nil)
                }
                .keyboardShortcut(.defaultAction)
                .disabled(!canConnect)
            }
            .padding(12)
        }
        .frame(width: 720, height: 540)
        .onAppear {
            if let first = firstSite("") {
                selectedID = first.id
                draft = first
                searching = true
            } else {
                placeholder = draft
            }
            loadPassword()
        }
        .onChange(of: draft.id) { _ in loadPassword() }
        .onChange(of: collapsed) { SiteManagerView.lastCollapsed = $0 }
        .sheet(item: $renamingFolder) { folder in
            TextInputDialog(title: "Rename Folder", message: "Leave the name empty to take the sites out of the folder.",
                            text: $folderName, confirmTitle: "Rename", allowsEmpty: true,
                            onCancel: { renamingFolder = nil }, onConfirm: { rename(folder.name) })
        }
        .sheet(item: $importHosts) { request in
            SSHConfigImportView(hosts: request.hosts, saved: store.sites, onImport: { profiles in
                importHosts = nil
                for profile in profiles { store.upsert(profile) }
                if let first = profiles.first {
                    placeholder = nil
                    query = ""
                    draft = first
                    selectedID = first.id
                }
            }, onClose: { importHosts = nil })
        }
        .alert("Nothing to import", isPresented: Binding(get: { importError != nil }, set: { if !$0 { importError = nil } })) {
            Button("OK", role: .cancel) {}
        } message: {
            Text(importError ?? "")
        }
    }

    private var isSearching: Bool { !query.trimmingCharacters(in: .whitespaces).isEmpty }

    /// The folders with the sites found by the search. The selected one stays while its name is
    /// being edited.
    private var shownGroups: [SiteGroup] {
        SiteProfile.grouped(store.sites.filter { $0.matches(query) || $0.id == selectedID })
    }

    /// A closed folder hides its sites, except while searching.
    private func isOpen(_ folder: String) -> Bool { isSearching || !collapsed.contains(folder) }

    /// The sites in the list, from top to bottom.
    private var shownSites: [SiteProfile] {
        shownGroups.filter { isOpen($0.folder) }.flatMap(\.sites)
    }

    /// The first site of the list that matches, one in an open folder if possible.
    private func firstSite(_ query: String) -> SiteProfile? {
        let sites = SiteProfile.grouped(store.sites.filter { $0.matches(query) }).flatMap(\.sites)
        return sites.first { !collapsed.contains($0.folderName) } ?? sites.first
    }

    private var folders: [String] { SiteProfile.grouped(store.sites).map(\.folder).filter { !$0.isEmpty } }

    private func rename(_ folder: String) {
        renamingFolder = nil
        store.renameFolder(folder, to: folderName)
        if let site = store.sites.first(where: { $0.id == draft.id }) { draft.folder = site.folder }
    }

    /// After a change of the search: keeps the site in the form when it matches, otherwise takes
    /// the first match, or none.
    private func selectMatch() {
        let current = store.sites.first { $0.id == draft.id && $0.matches(query) }
        selectedID = (current ?? firstSite(query))?.id
    }

    private func moveSelection(_ delta: Int) {
        let sites = shownSites
        guard let current = sites.firstIndex(where: { $0.id == selectedID }) else {
            // The selected site is hidden in a closed folder.
            if let first = sites.first { selectedID = first.id }
            return
        }
        selectedID = sites[max(0, min(sites.count - 1, current + delta))].id
    }

    private var canConnect: Bool {
        // Nothing is selected when the search matches nothing: the form then shows a site that is
        // not in the list. Without saved sites the form is the blank one.
        (selectedID != nil || store.sites.isEmpty) && draft.isValid && (draft.authMethod == .key || !password.isEmpty)
    }

    private func loadPassword() {
        password = SessionPasswords.shared.password(for: draft.id) ?? ""
    }

    private var sidebar: some View {
        VStack(spacing: 0) {
            HStack(spacing: 6) {
                Image(systemName: "magnifyingglass")
                    .foregroundStyle(.secondary)
                TextField("Search sites", text: $query)
                    .textFieldStyle(.plain)
                    .focused($searching)
                    .help("Name, folder, user, host or jump host. Return connects, ↑ and ↓ move through the list.")
                    .onChange(of: query) { _ in selectMatch() }
                if !query.isEmpty {
                    Button {
                        query = ""
                    } label: {
                        Image(systemName: "xmark.circle.fill")
                    }
                    .buttonStyle(.plain)
                    .foregroundStyle(.secondary)
                    .help("Clear search")
                }
            }
            .padding(8)
            .background {
                // Only while the search field has the focus: the list handles arrows itself.
                if searching {
                    ArrowKeyMonitor(whileTyping: true) { delta, _ in moveSelection(delta) }
                }
            }
            Divider()

            ScrollViewReader { proxy in
                List(selection: $selectedID) {
                    ForEach(shownGroups) { group in
                        if !group.folder.isEmpty { folderRow(group) }
                        if isOpen(group.folder) {
                            ForEach(group.sites) { site in
                                siteRow(site)
                                    .padding(.leading, group.folder.isEmpty ? 0 : 18)
                                    .tag(site.id)
                            }
                        }
                    }
                }
                .listStyle(.sidebar)
                .overlay {
                    if shownGroups.isEmpty {
                        Text("No sites found")
                            .foregroundStyle(.secondary)
                    }
                }
                .onChange(of: selectedID) { id in
                    if let id, let site = store.sites.first(where: { $0.id == id }) {
                        draft = site
                        proxy.scrollTo(id)
                    }
                }
            }

            Divider()
            HStack(spacing: 4) {
                Button {
                    var new = SiteProfile()
                    // Next to the selected site.
                    if selectedID != nil { new.folder = draft.folder }
                    collapsed.remove(new.folderName)
                    store.upsert(new)
                    query = ""
                    selectedID = new.id
                    draft = new
                } label: {
                    Image(systemName: "plus")
                }
                .buttonStyle(.borderless)
                .help("Add site")

                Button {
                    guard let id = selectedID, let site = store.sites.first(where: { $0.id == id }) else { return }
                    store.delete(site)
                    SessionPasswords.shared.remove(for: site.id)
                    LastFolders().remove(site.id)
                    let match = firstSite(query)
                    if match == nil { query = "" }
                    let next = match ?? firstSite("")
                    selectedID = next?.id
                    if let next {
                        draft = next
                    } else {
                        // Without this the autosave below would immediately recreate a "New Site".
                        let blank = SiteProfile()
                        placeholder = blank
                        draft = blank
                    }
                } label: {
                    Image(systemName: "minus")
                }
                .buttonStyle(.borderless)
                .disabled(selectedID == nil)
                .help("Remove site")

                Button {
                    showImport()
                } label: {
                    Image(systemName: "square.and.arrow.down")
                }
                .buttonStyle(.borderless)
                .help("Import hosts from ~/.ssh/config")

                Spacer()
            }
            .padding(8)
        }
        .frame(width: 230)
    }

    /// A click opens or closes the folder; the row itself cannot be selected.
    private func folderRow(_ group: SiteGroup) -> some View {
        Button {
            if collapsed.remove(group.folder) == nil { collapsed.insert(group.folder) }
        } label: {
            HStack(spacing: 6) {
                Image(systemName: "chevron.right")
                    .font(.system(size: 9, weight: .bold))
                    .rotationEffect(.degrees(isOpen(group.folder) ? 90 : 0))
                Image(systemName: "folder")
                Text(group.folder)
                    .fontWeight(.semibold)
                    .lineLimit(1)
                Spacer(minLength: 4)
                Text("\(group.sites.count)")
                    .monospacedDigit()
            }
            .font(.callout)
            .foregroundStyle(.secondary)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .contextMenu {
            Button("Rename Folder…") {
                folderName = group.folder
                renamingFolder = FolderRename(name: group.folder)
            }
        }
        .help("Click to open or close, right-click to rename")
    }

    private func siteRow(_ site: SiteProfile) -> some View {
        HStack(spacing: 8) {
            Image(systemName: "server.rack")
                .foregroundStyle(.secondary)
            VStack(alignment: .leading, spacing: 2) {
                Text(site.name)
                    .lineLimit(1)
                Text(site.subtitle)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
            }
        }
    }

    /// The folder field, with a menu of the folders in use.
    private var folderField: some View {
        LabeledContent("Folder") {
            HStack(spacing: 4) {
                TextField("Folder", text: $draft.folder, prompt: Text("Optional: group sites, e.g. Work"))
                    .labelsHidden()
                Menu {
                    if folders.isEmpty { Text("No folders yet. Type a name to make one.") }
                    ForEach(folders, id: \.self) { folder in
                        Button { draft.folder = folder } label: { Label(folder, systemImage: "folder") }
                    }
                    if !folders.isEmpty {
                        Divider()
                        Button("No Folder") { draft.folder = "" }
                    }
                } label: {
                    Image(systemName: "folder")
                }
                .menuStyle(.borderlessButton)
                .fixedSize()
                .help("Choose one of your folders")
            }
        }
    }

    private var detail: some View {
        Form {
            Section("Site") {
                TextField("Name", text: $draft.name)
                folderField
                TextField("Host", text: $draft.host)
                TextField("Port", value: $draft.port, formatter: NumberFormatter())
                TextField("Username", text: $draft.username)
                TextField("Jump host", text: $draft.proxyJump, prompt: Text("Optional: user@bastion.example.com:22"))
                    .help("ProxyJump: connect through this server first. Several jump hosts are separated by commas.")
            }

            Section("Authentication") {
                Picker("Method", selection: $draft.authMethod) {
                    Text("SSH key / agent").tag(AuthMethod.key)
                    Text("Password").tag(AuthMethod.password)
                }
                .pickerStyle(.segmented)

                switch draft.authMethod {
                case .key:
                    Text("Uses SSH keys or ssh-agent. Leave the identity file empty to rely on your default keys / agent.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                    HStack {
                        TextField("Identity file (optional)", text: $draft.identityFile)
                        Button("Choose...") { chooseIdentityFile() }
                    }
                case .password:
                    SecureField("Password", text: $password)
                    Text("Kept in memory only until stscp quits. It is never saved to disk or the Keychain.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
            }

            Section("Folders to Open") {
                TextField("Initial directory (. for home)", text: $draft.remotePath)
                Toggle("Reopen the folders used last time", isOn: $draft.reopenFolders)
                Text("Connecting shows both panels where you left them on this site. The initial directory is used the "
                    + "first time, and when the last folder is gone.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }

            Section {
                Toggle("Strict host key checking", isOn: $draft.strictHostKey)
                Picker("Assistant (AI)", selection: $draft.aiPolicy) {
                    ForEach(AIPolicy.allCases) { Text($0.label).tag($0) }
                }
            } header: {
                Text("Security")
            } footer: {
                Text("stscp shows the fingerprint of a new server key and asks before trusting it; with strict checking, "
                    + "ssh also refuses to connect whenever the key is not already in known_hosts. The assistant setting "
                    + "says which model may get data from this server (paths, listings, file samples, logs); for "
                    + "production servers choose a local model or turn it off.")
                    .font(.caption)
                    .foregroundStyle(.secondary)
            }
        }
        .formStyle(.grouped)
        .onChange(of: draft) { newValue in
            guard newValue != placeholder else { return }
            placeholder = nil
            store.upsert(newValue)
            if selectedID != newValue.id {
                // Edited while a search without matches hid it: show it again.
                query = ""
                selectedID = newValue.id
            }
        }
    }

    /// Lists the named hosts of `~/.ssh/config`; the checked ones become sites.
    private func showImport() {
        let url = FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent(".ssh/config")
        do {
            let hosts = try SSHConfigImport.load(url)
            if hosts.isEmpty {
                importError = "~/.ssh/config names no hosts (only patterns such as Host *)."
            } else {
                importHosts = ImportRequest(hosts: hosts)
            }
        } catch {
            importError = error.localizedDescription
        }
    }

    private func chooseIdentityFile() {
        let panel = NSOpenPanel()
        panel.title = "Choose SSH Private Key"
        panel.allowsMultipleSelection = false
        panel.canChooseFiles = true
        panel.canChooseDirectories = false
        panel.directoryURL = FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent(".ssh")
        if panel.runModal() == .OK, let url = panel.url {
            draft.identityFile = url.path
        }
    }
}

private struct FolderRename: Identifiable {
    let name: String
    var id: String { name }
}

private struct ImportRequest: Identifiable {
    let id = UUID()
    let hosts: [SSHConfigImport.Host]
}

/// The hosts found in `~/.ssh/config`, each with a checkbox; hosts that are already saved start
/// unchecked (port of the import window in `ui/site_manager.rs`).
struct SSHConfigImportView: View {
    let hosts: [SSHConfigImport.Host]
    let saved: [SiteProfile]
    let onImport: ([SiteProfile]) -> Void
    let onClose: () -> Void

    @State private var chosen: Set<String> = []

    var body: some View {
        VStack(alignment: .leading, spacing: 10) {
            Text("Import hosts from ~/.ssh/config").font(.title3.bold())
            Text("Each checked host becomes a site with its host name, user, port, identity file and jump host "
                 + "(ProxyJump). Hosts that are already saved are unchecked.")
                .font(.caption)
                .foregroundStyle(.secondary)
                .fixedSize(horizontal: false, vertical: true)
            List(hosts) { host in
                let profile = host.profile()
                Toggle(isOn: Binding(
                    get: { chosen.contains(host.alias) },
                    set: { if $0 { chosen.insert(host.alias) } else { chosen.remove(host.alias) } }
                )) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(host.alias)
                        Text(subtitle(host, profile))
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                }
                .disabled(!profile.isValid)
            }
            .listStyle(.bordered(alternatesRowBackgrounds: true))
            HStack {
                Spacer()
                Button("Cancel", action: onClose).keyboardShortcut(.cancelAction)
                Button("Import") {
                    onImport(hosts.filter { chosen.contains($0.alias) }.map { $0.profile() })
                }
                .keyboardShortcut(.defaultAction)
                .disabled(chosen.isEmpty)
            }
        }
        .padding(16)
        .frame(width: 560, height: 480)
        .onAppear {
            chosen = Set(hosts.filter { $0.profile().isValid && !$0.isSaved(in: saved) }.map(\.alias))
        }
    }

    private func subtitle(_ host: SSHConfigImport.Host, _ profile: SiteProfile) -> String {
        var text = profile.subtitle
        if let jump = profile.jump { text += " through \(jump)" }
        if host.isSaved(in: saved) { text += " · already saved" }
        for note in host.notes { text += " · \(note)" }
        return text
    }
}
