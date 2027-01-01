// Copyright 2026 slaski20
// SPDX-License-Identifier: Apache-2.0

import SwiftUI
import AppKit

struct CommanderView: View {
    @Environment(\.controlActiveState) private var controlActiveState
    @StateObject private var localPanel = LocalPanelModel(url: FileManager.default.homeDirectoryForCurrentUser)
    @StateObject private var remotePanel = RemotePanelModel()
    /// The right panel in "This Mac" mode (⌘⇧L): a second local folder instead of a server.
    @StateObject private var rightLocalPanel = LocalPanelModel(url: FileManager.default.homeDirectoryForCurrentUser)
    @State private var rightIsLocal = false
    @StateObject private var siteStore = SiteStore()
    @StateObject private var transferQueue = TransferQueue()
    @ObservedObject private var transferSettings = TransferSettings.shared

    @State private var activeSide: PanelSide = .local
    @State private var pendingDialog: PendingDialog?
    @State private var dialogText = ""
    @State private var showDeleteConfirmation = false
    @State private var showEmptyTrashConfirmation = false
    @State private var showOperationLog = false
    @State private var activitySummary: ActivitySummaryRequest?
    @State private var showSiteManager = false
    /// The panel whose path is a text field (⌘L).
    @State private var editingPath: PanelSide?
    /// The connection `followConnection` has seen.
    @State private var knownConnection: UUID?
    /// The saved site whose folders are remembered while connected.
    @State private var rememberedSite: SiteProfile.ID?
    /// Transfers to resume once their server is connected.
    @State private var resumeWhenConnected: [TransferTask] = []
    @State private var resumeQuestion: ResumeQuestion?
    /// Asked before connecting to resume transfers of a password site.
    @State private var askingPassword: SiteProfile?
    @State private var overwritePlan: TransferPlan?
    /// The plan whose configuration files are being reviewed with the assistant; asked again after.
    @State private var reviewingPlan: TransferPlan?
    @State private var cleanup: CleanupRequest?
    @State private var logWindow: LogWindowRequest?
    /// Plans that wait while an overwrite question is open (command-bar plans can bring several).
    @State private var queuedPlans: [TransferPlan] = []
    @State private var commandBar: CommandBarRequest?
    @State private var explainReport: ErrorHelp.Report?
    @State private var smartSearch: SmartSearchRequest?
    @State private var aiPreview: AIPreviewRequest?
    @State private var folderSync: FolderSyncRequest?
    @State private var batchRename: BatchRenameRequest?
    @State private var permissions: PermissionsRequest?
    @State private var showQuickView = false
    @State private var fileVersions: FileVersionsRequest?
    @State private var relay: RelayRequest?
    @State private var sendToServers: SendToServersRequest?
    @State private var showPalette = false
    /// This tab in `OpenConnections`.
    @State private var tabID = UUID()
    @Environment(\.openWindow) private var openWindow
    /// Remote files open in the editor (F4), uploaded again when saved.
    @StateObject private var remoteEdits = RemoteEditController()
    /// Panels reload once after a burst of finished transfers (Compare & Sync).
    @StateObject private var reloadThrottle = ReloadThrottle()

    var body: some View {
        followed
            .navigationTitle(windowTitle)
            .background(WindowAccessor { WindowTabs.adopt($0) })
            .modifier(LaunchSiteConnector(store: siteStore) { connect(to: $0, password: $1) })
            .sheet(item: $fileVersions) { request in
                FileVersionsView(request: request,
                                 onRestore: { version in
                                     fileVersions = nil
                                     Task { await remotePanel.restoreVersion(version, of: request.path) }
                                 },
                                 onClose: { fileVersions = nil })
            }
            .sheet(item: $relay) { request in
                RelayView(request: request,
                          onCopy: { target, password, folder in
                              relay = nil
                              startRelay(request, target: target, password: password, folder: folder)
                          },
                          onClose: { relay = nil })
            }
            .sheet(item: $sendToServers) { request in
                SendToServersView(request: request,
                                  onSend: { servers in
                                      sendToServers = nil
                                      send(servers)
                                  },
                                  onClose: { sendToServers = nil })
            }
            .sheet(isPresented: $showPalette) {
                CommandPaletteView(onRun: { perform($0) }, onClose: { showPalette = false })
            }
            .sheet(item: $commandBar) { request in
                CommandBarView(
                    context: request.context,
                    session: request.isConnected ? request.session : nil,
                    onRun: { items in runPlan(items, session: request.session) },
                    onClose: { commandBar = nil }
                )
            }
            .sheet(item: $explainReport) { report in
                ExplainErrorView(report: report, onClose: { explainReport = nil })
            }
            .sheet(item: $smartSearch) { request in
                SmartSearchView(
                    context: request.context,
                    session: request.session,
                    onRun: { plan, text in runSmartSearch(plan, request: text, session: request.session) },
                    onClose: { smartSearch = nil }
                )
            }
            .sheet(item: $aiPreview) { request in
                AIPreviewView(mode: request.mode, onClose: {
                    aiPreview = nil
                    request.afterClose()
                })
            }
            .sheet(item: $cleanup) { request in
                CleanupView(mode: request.mode, session: request.session, folder: request.folder, home: request.home,
                            utcOffsetMinutes: request.utcOffsetMinutes,
                            onTrash: { paths, title in
                                cleanup = nil
                                trashCleanup(paths, title: title, session: request.session)
                            },
                            onClose: { cleanup = nil })
            }
            .sheet(item: $logWindow) { request in
                LogWindowView(context: request.context, session: request.session, onClose: { logWindow = nil })
            }
            .sheet(item: $folderSync) { request in
                FolderSyncView(localRoot: request.localRoot, target: request.target,
                               onRun: { plan, exclude in
                                   folderSync = nil
                                   runSync(plan, request: request, exclude: exclude)
                               },
                               onClose: { folderSync = nil })
            }
            .sheet(item: $batchRename) { request in
                BatchRenameView(place: request.isLocal ? "on this Mac" : "on the server", paths: request.paths,
                                taken: request.taken,
                                home: request.isLocal ? FileManager.default.homeDirectoryForCurrentUser.path
                                    : remotePanel.home,
                                policy: request.isLocal ? .any : remotePanel.profile?.aiPolicy ?? .any,
                                onRename: { rows in
                                    batchRename = nil
                                    renameBatch(rows, side: request.side)
                                },
                                onClose: { batchRename = nil })
            }
            .sheet(item: $permissions) { request in
                PermissionsView(message: request.message, initialMode: request.targets[0].mode,
                                onApply: { mode in
                                    permissions = nil
                                    applyPermissions(mode, request: request)
                                },
                                onClose: { permissions = nil })
            }
            .alert(item: editConflictBinding) { conflict in
                Alert(
                    title: Text("“\(conflict.name)” changed on the server"),
                    message: Text("\(conflict.path) was changed on the server after stscp downloaded it for editing (or last "
                                  + "uploaded your changes). Uploading your version replaces it, and that cannot be undone."),
                    primaryButton: .destructive(Text("Upload My Version")) {
                        remoteEdits.answer(conflict, upload: true, stop: false)
                    },
                    secondaryButton: .cancel(Text("Stop Editing")) {
                        remoteEdits.answer(conflict, upload: false, stop: true)
                    }
                )
            }
    }

    /// `core` with what happens on connecting: the last folders and unfinished transfers.
    private var followed: some View {
        core
            .onChange(of: remotePanel.connectionState) { _ in followConnection() }
            .onChange(of: remotePanel.isBusy) { _ in followConnection() }
            .onChange(of: remotePanel.currentPath) { _ in followConnection() }
            .onChange(of: localPanel.currentURL) { _ in followConnection() }
            .sheet(item: $askingPassword) { site in
                SitePasswordView(profile: site, onConnect: { password in
                    askingPassword = nil
                    connect(to: site, password: password)
                }, onCancel: {
                    askingPassword = nil
                    resumeWhenConnected = []
                })
            }
            .alert(resumeQuestion.map { "Connect to \($0.site.name)?" } ?? "",
                   isPresented: Binding(get: { resumeQuestion != nil }, set: { if !$0 { resumeQuestion = nil } }),
                   presenting: resumeQuestion) { question in
                Button("Connect and Resume") { connectAndResume(question.tasks, on: question.site) }
                Button("Cancel", role: .cancel) {}
            } message: { question in
                Text("These transfers belong to \(question.site.name), and this tab is connected to \(question.current). "
                    + "Connecting closes that connection; its running transfers stop and can be resumed later. "
                    + "To keep both, open a new tab first.")
            }
    }

    private var core: some View {
        VStack(spacing: 0) {
            toolbar
            Divider()

            HStack(spacing: 0) {
                LocalPanelView(
                    model: localPanel,
                    isActive: activeSide == .local,
                    onActivate: { activeSide = .local },
                    onTransfer: { items, move in
                        if rightIsLocal {
                            copyLocalItems(items, into: .remote, move: move)
                        } else {
                            uploadItems(items, move: move)
                        }
                    },
                    onPermissions: { showPermissions(.local) },
                    onDropDownload: { payload in
                        // Remote paths are only meaningful for the connection they were dragged from.
                        guard remotePanel.isConnected, payload.connectionToken == remotePanel.connectionToken else { return false }
                        downloadRemotePaths(payload.entries)
                        return true
                    },
                    onMoveInto: { paths, folder in moveWithin(.local, paths, into: folder) },
                    otherIsLocal: rightIsLocal,
                    onDropLocal: rightIsLocal ? { (entries: [LocalDragPayload.Entry]) -> Bool in
                        copyLocalPaths(entries, into: .local, move: false)
                        return true
                    } : nil,
                    isEditingPath: editingPathBinding(.local)
                )

                Divider()

                if rightIsLocal {
                    LocalPanelView(
                        model: rightLocalPanel,
                        isActive: activeSide == .remote,
                        onActivate: { activeSide = .remote },
                        onTransfer: { items, move in copyLocalItems(items, into: .local, move: move) },
                        onPermissions: { showPermissions(.remote) },
                        onDropDownload: { _ in false },
                        onMoveInto: { paths, folder in moveWithin(.remote, paths, into: folder) },
                        title: "This Mac",
                        otherIsLocal: true,
                        onDropLocal: { entries in
                            copyLocalPaths(entries, into: .remote, move: false)
                            return true
                        },
                        onShowServer: { perform(.toggleRightPanel) },
                        isEditingPath: editingPathBinding(.remote)
                    )
                } else {
                    RemotePanelView(
                        model: remotePanel,
                        isActive: activeSide == .remote,
                        onActivate: { activeSide = .remote },
                        onTransfer: { items, move in downloadItems(items, move: move) },
                        onPermissions: { showPermissions(.remote) },
                        onOpenSiteManager: { showSiteManager = true },
                        onDropUpload: { entries in uploadLocalPaths(entries) },
                        onMoveInto: { paths, folder in Task { await remotePanel.moveItems(paths, into: folder) } },
                        onExplain: { message in explain(title: "Connection failed", message: message, remote: true) },
                        onShowThisMac: { perform(.toggleRightPanel) },
                        isEditingPath: editingPathBinding(.remote)
                    )
                }
            }

            if showQuickView {
                Divider()
                QuickViewPanel(target: quickViewTarget)
                    .frame(height: 240)
            }

            if !transferQueue.tasks.isEmpty {
                TransferQueueView(queue: transferQueue,
                                  onExplain: { explain(title: "Transfer failed", message: $0, remote: true) },
                                  onResume: { resumeTransfers($0) })
            }

            if transferSettings.showFunctionBar {
                Divider()
                functionBar
            }
        }
        .background(Color(nsColor: .windowBackgroundColor))
        // ↑/↓ move the selection in the active panel, ⇧↑/⇧↓ extend it.
        .background(ArrowKeyMonitor { delta, extend in
            switch activeSide {
            case .local: localPanel.moveCursor(by: delta, extend: extend)
            case .remote:
                if rightIsLocal {
                    rightLocalPanel.moveCursor(by: delta, extend: extend)
                } else {
                    remotePanel.moveCursor(by: delta, extend: extend)
                }
            }
        })
        // Closing the window must not leave the SSH ControlMaster running in the background.
        .onDisappear {
            // Unfinished transfers wait for the next tab, or the next run.
            TransferStore.shared.giveBack(transferQueue.suspend())
            remoteEdits.removeAllCopies()
            OpenConnections.shared.unregister(tabID)
            Task { await remotePanel.disconnect() }
        }
        .onAppear {
            transferQueue.maxConcurrent = transferSettings.parallelTransfers
            transferQueue.keepVersions = transferSettings.keepVersions
            transferQueue.verifyTransfers = transferSettings.verifyTransfers
            transferQueue.onOverwrite = { [remotePanel] session, path, version in
                Task { await remotePanel.recordOverwrite(session: session, path: path, version: version) }
            }
            transferQueue.keepUnfinished(in: .shared)
            transferQueue.restore(TransferStore.shared.claim())
            OpenConnections.shared.register(tabID, model: remotePanel)
            remoteEdits.queue = transferQueue
            remoteEdits.currentSession = { [remotePanel] in remotePanel.isConnected ? remotePanel.session : nil }
            remoteEdits.onUploaded = { [remotePanel] in Task { await remotePanel.reload() } }
        }
        .onChange(of: transferSettings.parallelTransfers) { transferQueue.maxConcurrent = $0 }
        .onChange(of: transferSettings.keepVersions) { transferQueue.keepVersions = $0 }
        .onChange(of: transferSettings.verifyTransfers) { transferQueue.verifyTransfers = $0 }
        .onReceive(NotificationCenter.default.publisher(for: .focusCommanderPanel)) { notification in
            guard controlActiveState == .key,
                  let side = notification.object as? PanelSide else { return }
            activeSide = side
        }
        .onReceive(NotificationCenter.default.publisher(for: .commanderAction)) { notification in
            guard controlActiveState == .key,
                  let action = notification.object as? CommanderAction else { return }
            perform(action)
        }
        .alert(item: localErrorBinding) { error in
            Alert(
                title: Text("Local file operation failed"),
                message: Text(error.message),
                primaryButton: .default(Text("Explain")) {
                    explain(title: "Local file operation failed", message: error.message, remote: false)
                },
                secondaryButton: .cancel(Text("OK"))
            )
        }
        .alert(item: rightLocalErrorBinding) { error in
            Alert(
                title: Text("Local file operation failed"),
                message: Text(error.message),
                primaryButton: .default(Text("Explain")) {
                    explain(title: "Local file operation failed", message: error.message, remote: false)
                },
                secondaryButton: .cancel(Text("OK"))
            )
        }
        .alert(item: remoteErrorBinding) { error in
            Alert(
                title: Text("Remote operation failed"),
                message: Text(error.message),
                primaryButton: .default(Text("Explain")) {
                    explain(title: "Remote operation failed", message: error.message, remote: true)
                },
                secondaryButton: .cancel(Text("OK"))
            )
        }
        .alert("Delete selected items?", isPresented: $showDeleteConfirmation) {
            Button("Cancel", role: .cancel) {}
            Button("Delete", role: .destructive) {
                deleteActiveSelection()
            }
        } message: {
            Text(deleteConfirmationMessage)
        }
        .alert(
            overwritePlan.map(overwriteTitle) ?? "",
            // Dismissed without a button: treat it as Cancel.
            isPresented: Binding(get: { overwritePlan != nil }, set: { if !$0, overwritePlan != nil { overwriteAnswered() } }),
            presenting: overwritePlan
        ) { plan in
            Button("Overwrite", role: .destructive) {
                overwriteAnswered()
                start(plan, includingExisting: true)
            }
            if plan.conflicts.count < plan.items.count {
                Button("Skip Existing") {
                    overwriteAnswered()
                    start(plan, includingExisting: false)
                }
            }
            if canReview(plan) {
                Button("Check Changes with AI…") { review(plan) }
            }
            Button("Cancel", role: .cancel) { overwriteAnswered() }
        } message: { plan in
            Text(overwriteMessage(plan))
        }
        .sheet(item: $pendingDialog) { dialog in
            TextInputDialog(
                title: dialog.title,
                message: dialog.message,
                text: $dialogText,
                confirmTitle: dialog.confirmTitle,
                onCancel: { pendingDialog = nil },
                onConfirm: { confirm(dialog) }
            )
        }
        .alert("Empty the server trash?", isPresented: $showEmptyTrashConfirmation) {
            Button("Cancel", role: .cancel) {}
            Button("Empty Trash", role: .destructive) {
                Task { await remotePanel.emptyTrash() }
            }
        } message: {
            Text("Everything in ~/\(SSHSession.trashFolder) on this server is deleted for good, and deletes in the operation log can no longer be undone.")
        }
        .sheet(isPresented: $showOperationLog) {
            OperationLogView(model: remotePanel, makeSummary: makeActivitySummary, onClose: { showOperationLog = false })
        }
        .sheet(item: $activitySummary) { request in
            ActivitySummaryView(request: request, onClose: { activitySummary = nil })
        }
        .sheet(isPresented: $showSiteManager) {
            SiteManagerView(
                store: siteStore,
                onConnect: { profile, password in
                    showSiteManager = false
                    connect(to: profile, password: password)
                },
                onClose: { showSiteManager = false }
            )
        }
    }

    private func connect(to profile: SiteProfile, password: String?) {
        rightIsLocal = false
        activeSide = .remote
        let last = remembersFolders(profile) ? LastFolders().folders(for: profile.id) : nil
        remotePanel.lastFolder = last.map { (site: profile.id, path: $0.remote) }
        Task { await remotePanel.connect(to: profile, password: password) }
    }

    // MARK: - Last folders and unfinished transfers

    private func editingPathBinding(_ side: PanelSide) -> Binding<Bool> {
        Binding(get: { editingPath == side }, set: { editing in
            if editing {
                editingPath = side
                activeSide = side
            } else if editingPath == side {
                editingPath = nil
            }
        })
    }

    /// Only for sites in the Site Manager, unless switched off there.
    private func remembersFolders(_ profile: SiteProfile) -> Bool {
        profile.reopenFolders && siteStore.sites.contains { $0.id == profile.id }
    }

    /// Runs on every change of either panel: notices a new connection and remembers the folders.
    private func followConnection() {
        guard remotePanel.isConnected, let profile = remotePanel.profile else {
            rememberedSite = nil
            return
        }
        if knownConnection != remotePanel.connectionToken {
            knownConnection = remotePanel.connectionToken
            justConnected(to: profile)
        }
        // "." until the first listing; a folder being opened may turn out to be unreadable.
        guard let rememberedSite, !remotePanel.isBusy, remotePanel.currentPath.hasPrefix("/") else { return }
        LastFolders().set(.init(local: localPanel.currentURL.path, remote: remotePanel.currentPath), for: rememberedSite)
    }

    private func justConnected(to profile: SiteProfile) {
        rememberedSite = nil
        if remembersFolders(profile) {
            if let last = LastFolders().folders(for: profile.id), last.local != localPanel.currentURL.path {
                var isFolder: ObjCBool = false
                if FileManager.default.fileExists(atPath: last.local, isDirectory: &isFolder), isFolder.boolValue {
                    localPanel.navigate(to: URL(fileURLWithPath: last.local))
                }
            }
            rememberedSite = profile.id
        }
        let waiting = resumeWhenConnected
        resumeWhenConnected = []
        resumeHere(waiting, on: profile)
    }

    /// Runs those of `tasks` that belong to the connected server. Returns whether there were any.
    @discardableResult
    private func resumeHere(_ tasks: [TransferTask], on profile: SiteProfile) -> Bool {
        var any = false
        for task in tasks where task.canResume {
            guard let saved = task.saved, saved.site.isSameServer(as: profile) else { continue }
            any = true
            let (isUpload, isMove) = (saved.spec.direction == .upload, saved.spec.isMove)
            transferQueue.resume(task, session: remotePanel.session) {
                scheduleReload(local: !isUpload || isMove, remote: isUpload || isMove)
            }
        }
        return any
    }

    /// "Resume" in the transfer list: at once on the connected server, otherwise after connecting.
    private func resumeTransfers(_ tasks: [TransferTask]) {
        let connected = remotePanel.isConnected ? remotePanel.profile : nil
        if let connected, resumeHere(tasks, on: connected) { return }
        guard let stored = tasks.compactMap(\.saved).first?.site else { return }
        // The saved site, so that its current settings apply.
        let site = siteStore.sites.first { $0.isSameServer(as: stored) } ?? stored
        if let connected {
            resumeQuestion = ResumeQuestion(site: site, current: connected.name, tasks: tasks)
        } else {
            connectAndResume(tasks, on: site)
        }
    }

    private func connectAndResume(_ tasks: [TransferTask], on site: SiteProfile) {
        resumeWhenConnected = tasks
        let password = SessionPasswords.shared.password(for: site.id)
        if site.authMethod == .password, password == nil {
            askingPassword = site
        } else {
            connect(to: site, password: password)
        }
    }

    private var deleteConfirmationMessage: String {
        if let local = activeLocal {
            let count = local.selectedItems.count
            if count == 1, let item = local.selectedItems.first {
                return "Move \(item.name) to Trash?"
            }
            return "Move \(count) selected items to Trash?"
        }
        let items = remotePanel.selectedItems
        return OperationJournal.deleteMessage(names: items.map(\.name), home: remotePanel.home, paths: items.map(\.path))
    }

    /// Icons only (labels in Settings > Window); everything else is in All Commands (⌘⇧P) and the menus.
    private var toolbar: some View {
        HStack(spacing: 6) {
            toolButton("Up", "arrow.up", "Go to parent folder (local)") { localPanel.goParent() }
            toolButton("Home", "house", "Home folder (local)") { localPanel.goHome() }
            toolButton("Downloads", "arrow.down.circle", "Downloads (local)") { localPanel.goDownloads() }

            Divider().frame(height: 22)

            toolButton("Sites", "server.rack", "Site Manager (⌘⇧S)") { showSiteManager = true }
            if remotePanel.isConnected {
                toolButton("Disconnect", "xmark.circle", "Disconnect (⌘⇧D)") { Task { await remotePanel.disconnect() } }
            }
            toolButton("Undo", "arrow.uturn.backward",
                       remotePanel.journal.last.map { "Undo “\($0.title)” (⌥⌘Z)" } ?? "Undo the last change on the server (⌥⌘Z)") {
                perform(.undo)
            }
            .disabled(!remotePanel.canUndo)
            toolButton("Versions", "clock.arrow.circlepath", "Versions of the selected server file (⌘⇧V)") { perform(.versions) }

            Divider().frame(height: 22)

            Toggle(isOn: showHiddenBinding) { toolLabel("Hidden", "eye") }
                .toggleStyle(.button)
                .help("Show hidden files in active panel")
            toolButton("Compare", "rectangle.split.2x1", "Compare & Sync: compare the two folders and synchronize them (⌘⇧C)") {
                perform(.compareFolders)
            }
            Toggle(isOn: $showQuickView) { toolLabel("Quick View", "rectangle.bottomthird.inset.filled") }
                .toggleStyle(.button)
                .help("Quick View: show the selected text file, log or image below the panels (⌘Y)")

            Divider().frame(height: 22)

            toolButton(activeLocal != nil ? "Terminal" : "SSH Terminal", "terminal",
                       "Open a terminal in the active panel's folder; SSH shell for the server panel (⌥⌘T)") {
                perform(.openTerminal)
            }

            Spacer()

            Menu {
                Button("Command… (⌘K)") { perform(.commandBar) }
                Button("Smart Search… (⌘⇧F)") { perform(.smartSearch) }
                Button("AI Preview… (⇧F3)") { perform(.aiPreview) }
                Divider()
                Menu("Server Tools") {
                    Button("What Takes Space on the Server?…") { perform(.serverSpace) }
                    Button("Duplicates and Junk…") { perform(.duplicates) }
                    Button("What Happened Then? (Logs)…") { perform(.logWindow) }
                }
                Menu("Privacy") {
                    Button("Show Next Request Before Sending") { perform(.previewNextAIRequest) }
                    Button("AI Request Log…") { perform(.aiRequestLog) }
                }
            } label: {
                Text("✦ AI")
            }
            .menuStyle(.borderlessButton)
            .fixedSize()
            .help("Assistant: plain-words commands, smart search, AI preview and server tools")

            toolButton("Commands", "command", "All Commands (⌘⇧P)") { perform(.palette) }
        }
        .labelStyle(transferSettings.toolbarLabels ? AnyLabelStyle(.titleAndIcon) : AnyLabelStyle(.iconOnly))
        .padding(.horizontal, 10)
        .padding(.vertical, 6)
    }

    private func toolLabel(_ title: String, _ systemImage: String) -> some View {
        Label(title, systemImage: systemImage)
    }

    private func toolButton(_ title: String, _ systemImage: String, _ help: String,
                            action: @escaping () -> Void) -> some View {
        Button(action: action) { toolLabel(title, systemImage) }
            .help(help)
    }

    /// "folder ⇄ site" for the window and its tab.
    private var windowTitle: String {
        let local = localPanel.currentURL.lastPathComponent
        if rightIsLocal { return "\(local) ⇄ \(rightLocalPanel.currentURL.lastPathComponent)" }
        guard remotePanel.isConnected, let site = remotePanel.profile else { return local.isEmpty ? "stscp" : local }
        return "\(local) ⇄ \(site.name)"
    }

    private var functionBar: some View {
        HStack(spacing: 8) {
            commandButton("F3 View", "eye", action: .viewFile)
            commandButton("F4 Edit", "square.and.pencil", action: .editFile)
            // Direction follows the active panel, so one Copy/Move pair covers upload and download.
            commandButton(activeSide == .local ? "F5 Copy →" : "F5 ← Copy", "doc.on.doc", action: .copy)
            commandButton(activeSide == .local ? "F6 Move →" : "F6 ← Move", "arrow.right.doc.on.clipboard", action: .move)
            commandButton("New Folder", "folder.badge.plus", action: .newFolder)
            commandButton("Rename", "pencil", action: .rename)
            commandButton("Delete", "trash", action: .delete)
            commandButton("Refresh", "arrow.clockwise", action: .refresh)
            commandButton(activeLocal != nil ? "Terminal" : "SSH Terminal", "terminal", action: .openTerminal)
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 6)
        .background(Color.primary.opacity(0.03))
    }

    private func commandButton(_ title: String, _ systemImage: String, action: CommanderAction) -> some View {
        FunctionBarButton(title: title, systemImage: systemImage) { perform(action) }
    }

    private func perform(_ action: CommanderAction) {
        switch action {
        case .copy, .move:
            let move = action == .move
            if let source = activeLocal, localModel(activeSide.other) != nil {
                copyLocalItems(source.selectedItems, into: activeSide.other, move: move)
                return
            }
            switch activeSide {
            case .local: uploadItems(localPanel.selectedItems, move: move)
            case .remote: downloadItems(remotePanel.selectedItems, move: move)
            }
        case .rename:
            renameActiveSelection()
        case .delete:
            let hasSelection = !(activeLocal.map { $0.selectedItems.isEmpty } ?? remotePanel.selectedItems.isEmpty)
            guard hasSelection else { return }
            showDeleteConfirmation = true
        case .newFolder:
            newFolderInActivePanel()
        case .newFile:
            newFileInActivePanel()
        case .refresh:
            refreshActivePanel()
        case .openTerminal:
            openTerminalForActivePanel()
        case .viewFile:
            viewSelectedFile()
        case .siteManager:
            showSiteManager = true
        case .disconnect:
            Task { await remotePanel.disconnect() }
        case .commandBar:
            showCommandBar()
        case .smartSearch:
            showSmartSearch()
        case .aiPreview:
            showAIPreview()
        case .undo:
            Task { await remotePanel.undoLast() }
        case .operationLog:
            showOperationLog = true
        case .emptyTrash:
            if remotePanel.isConnected { showEmptyTrashConfirmation = true }
        case .compareFolders:
            showFolderSync()
        case .editFile:
            editSelectedFile()
        case .quickView:
            showQuickView.toggle()
        case .batchRename:
            showBatchRename()
        case .changePermissions:
            showPermissions(activeSide)
        case .serverSpace:
            showCleanup(.space)
        case .duplicates:
            showCleanup(.duplicates)
        case .logWindow:
            showLogWindow()
        case .activitySummary:
            activitySummary = makeActivitySummary()
        case .aiRequestLog:
            AIRequestLogView.show()
        case .previewNextAIRequest:
            AIRequestGate.previewNextPending = true
        case .versions:
            showVersions()
        case .copyToServer:
            showRelay()
        case .sendToServers:
            showSendToServers()
        case .palette:
            showPalette = true
        case .toggleHidden:
            showHiddenBinding.wrappedValue.toggle()
        case .focusLocal:
            activeSide = .local
        case .focusRemote:
            activeSide = .remote
        case .newTab:
            WindowTabs.newTab(openWindow)
        case .toggleFunctionBar:
            transferSettings.showFunctionBar.toggle()
        case .toggleRightPanel:
            toggleRightPanel()
        case .editPath:
            if activeLocal != nil || remotePanel.isConnected { editingPath = activeSide }
        }
    }

    // MARK: - This Mac in the right panel

    /// The local model of a side: the left panel always, the right one in "This Mac" mode.
    private func localModel(_ side: PanelSide) -> LocalPanelModel? {
        side == .local ? localPanel : (rightIsLocal ? rightLocalPanel : nil)
    }

    private var activeLocal: LocalPanelModel? { localModel(activeSide) }

    /// Switches the right panel between a server and a second local folder. Showing this Mac
    /// closes the connection, like Disconnect.
    private func toggleRightPanel() {
        if rightIsLocal {
            rightIsLocal = false
        } else {
            Task { await remotePanel.disconnect() }
            rightLocalPanel.reload()
            rightIsLocal = true
        }
        activeSide = .remote
    }

    private func copyLocalItems(_ items: [LocalFileItem], into side: PanelSide, move: Bool) {
        copyLocalPaths(items.map { .init(path: $0.url.path, isDirectory: $0.isDirectory) }, into: side, move: move)
    }

    /// Copies (or moves) local items into the folder of the local panel on `side`, through the
    /// queue and its overwrite question, like uploads and downloads.
    private func copyLocalPaths(_ entries: [LocalDragPayload.Entry], into side: PanelSide, move: Bool) {
        guard let target = localModel(side) else { return }
        planLocal(entries, on: target, folder: target.currentURL, route: .local(into: side), move: move)
    }

    /// Rows of a local panel dropped on one of its folders move there. On one disk that is a
    /// rename; a folder on another disk gets a verified copy, like a move between two panels.
    private func moveWithin(_ side: PanelSide, _ paths: [String], into folder: String) {
        guard let panel = localModel(side) else { return }
        let entries = paths.map { path -> LocalDragPayload.Entry in
            var isDirectory: ObjCBool = false
            FileManager.default.fileExists(atPath: path, isDirectory: &isDirectory)
            return .init(path: path, isDirectory: isDirectory.boolValue)
        }
        planLocal(entries, on: panel, folder: URL(fileURLWithPath: folder), route: .within(side), move: true)
    }

    /// Checks local items against `folder` and proposes their transfer; errors show in `target`.
    private func planLocal(_ entries: [LocalDragPayload.Entry], on target: LocalPanelModel, folder: URL,
                           route: TransferPlan.Route, move: Bool) {
        guard !entries.isEmpty else { return }
        var items: [PlannedTransfer] = []
        var mismatched: [String] = []
        var refused: [String] = []
        for entry in entries {
            let source = URL(fileURLWithPath: entry.path)
            let destination = folder.appendingPathComponent(source.lastPathComponent)
            if let problem = LocalCopy.problem(source: source, destination: destination, isDirectory: entry.isDirectory) {
                refused.append(problem)
                continue
            }
            var isDirectory: ObjCBool = false
            let exists = FileManager.default.fileExists(atPath: destination.path, isDirectory: &isDirectory)
            if exists, isDirectory.boolValue != entry.isDirectory {
                mismatched.append(source.lastPathComponent)
                continue
            }
            items.append(PlannedTransfer(name: source.lastPathComponent, localURL: destination, remotePath: "",
                                         isDirectory: entry.isDirectory, remoteSize: nil, exists: exists, source: source))
        }
        if !refused.isEmpty {
            target.error = LocalOperationError(message: (move ? "Not moved: " : "Not copied: ") + refused.joined(separator: "; ") + ".")
        }
        guard !items.isEmpty || !mismatched.isEmpty else { return }
        propose(TransferPlan(route: route, move: move, items: items, mismatched: mismatched))
    }

    // MARK: - Versions, Copy to Another Server, Send to Servers

    private func showVersions() {
        guard remotePanel.isConnected else {
            remotePanel.error = RemoteOperationError(message: "Connect to a site first: versions are kept on the server.")
            return
        }
        guard let item = remotePanel.selectedItems.first(where: { !$0.isDirectory && !$0.isParentNavigation }) else {
            remotePanel.error = RemoteOperationError(message: "Select a file in the remote panel to see its versions.")
            return
        }
        fileVersions = FileVersionsRequest(session: remotePanel.session, path: item.path)
    }

    private func showRelay() {
        let items = remotePanel.selectedItems.filter { !$0.isParentNavigation }
        guard remotePanel.isConnected, !items.isEmpty else {
            remotePanel.error = RemoteOperationError(message: "Select files or folders in the remote panel first.")
            return
        }
        let current = remotePanel.profile?.id
        let open = OpenConnections.shared.others(except: remotePanel)
            .map { RelayRequest.Target.open(label: $0.label, session: $0.session) }
        let sites = siteStore.sites.filter { $0.id != current }.map { RelayRequest.Target.site($0) }
        relay = RelayRequest(source: remotePanel.session, sourceName: remotePanel.profile?.name ?? "this server",
                             items: items, targets: open + sites, folder: "~")
    }

    /// Connects when needed, skips items that already exist on the target (never replaces), and
    /// queues one relay per item; a connection opened for this is closed when its transfers end.
    private func startRelay(_ request: RelayRequest, target: RelayRequest.Target, password: String?, folder: String) {
        let compress = transferSettings.compressFolderTransfers
        Task {
            let session: SSHSession
            let home: String
            let name: String
            var temporary = false
            do {
                switch target {
                case .open(let label, let open):
                    session = open
                    home = try await open.remoteHomeDirectory()
                    name = label
                case .site(let site):
                    let typed = MultiServer.password(for: site, typed: password ?? "")
                    let connected = try await MultiServer.connect(site, password: typed)
                    session = connected.0
                    home = connected.1
                    if let typed, site.authMethod == .password { SessionPasswords.shared.set(typed, for: site.id) }
                    name = site.name
                    temporary = true
                }
            } catch {
                remotePanel.error = RemoteOperationError(message: error.localizedDescription)
                return
            }
            let destination = MultiServer.resolveFolder(folder, home: home)
            var tasks: [TransferTask] = []
            do {
                guard try await session.itemKinds([destination]).first == .directory else {
                    throw SSHError.commandFailed("The folder \(destination) does not exist on \(name).")
                }
                let kinds = try await session.itemKinds(request.items.map { RemotePath.join(destination, $0.name) })
                let skipped = MultiServer.taken(request.items.map(\.name), kinds: kinds)
                for (item, kind) in zip(request.items, kinds) where kind == .missing {
                    tasks.append(transferQueue.enqueueRelay(source: request.source, target: session, targetName: name,
                                                            sourcePath: item.path, targetFolder: destination,
                                                            isDirectory: item.isDirectory, compress: compress))
                }
                if !skipped.isEmpty {
                    remotePanel.error = RemoteOperationError(message: "Already on \(name) in \(destination), skipped (nothing is "
                                                             + "replaced): \(RelayView.names(skipped))")
                }
            } catch {
                remotePanel.error = RemoteOperationError(message: error.localizedDescription)
            }
            if temporary { disconnectWhenDone(session, tasks) }
        }
    }

    private func showSendToServers() {
        let source = activeLocal ?? localPanel
        let items = source.selectedItems.filter { !$0.isParentNavigation }
        guard !items.isEmpty else {
            source.error = LocalOperationError(message: "Select files or folders in the local panel first.")
            return
        }
        sendToServers = SendToServersRequest(local: items.map { (url: $0.url, isDirectory: $0.isDirectory) },
                                             sites: siteStore.sites,
                                             folder: remotePanel.isConnected ? remotePanel.currentPath : "~")
    }

    /// Queues the previewed uploads on every server; each connection closes when its transfers end.
    private func send(_ servers: [SendToServersView.Ready]) {
        let compress = transferSettings.compressFolderTransfers
        for server in servers {
            var tasks: [TransferTask] = []
            for (url, planned) in server.items where planned.sends {
                tasks.append(transferQueue.enqueueUpload(session: server.session, site: server.site, localURL: url,
                                                         remotePath: planned.remotePath, isDirectory: planned.isDirectory,
                                                         compress: compress) { [remotePanel] in
                    Task { await remotePanel.reload() }
                })
            }
            disconnectWhenDone(server.session, tasks)
        }
    }

    /// Closes a connection opened only for these transfers once all of them are done or failed.
    private func disconnectWhenDone(_ session: SSHSession, _ tasks: [TransferTask]) {
        Task {
            while tasks.contains(where: { !$0.isFinished }) {
                try? await Task.sleep(nanoseconds: 1_000_000_000)
            }
            await session.disconnect()
        }
    }

    private func openTerminalForActivePanel() {
        if let local = activeLocal {
            let folder = local.currentURL
            Task {
                do {
                    try await TerminalLauncher.openLocal(at: folder)
                } catch {
                    local.error = LocalOperationError(message: "Cannot open Terminal: \(error.localizedDescription)")
                }
            }
            return
        }
        switch activeSide {
        case .local:
            break
        case .remote:
            guard remotePanel.isConnected else {
                remotePanel.error = RemoteOperationError(message: "Connect to a site before opening a remote terminal.")
                return
            }
            let session = remotePanel.session
            let path = remotePanel.currentPath
            Task {
                do {
                    let arguments = try await session.interactiveShellArguments(startingIn: path)
                    try await TerminalLauncher.run(executable: "/usr/bin/ssh", arguments: arguments)
                } catch {
                    remotePanel.error = RemoteOperationError(message: "Cannot open remote terminal: \(error.localizedDescription)")
                }
            }
        }
    }

    private func viewSelectedFile() {
        let editor = EditorSettings.shared
        if let local = activeLocal {
            guard let item = local.selectedItems.first(where: { !$0.isDirectory }) else { return }
            Task {
                do {
                    try await editor.open(item.url)
                } catch {
                    local.error = LocalOperationError(message: "Cannot open \(item.name): \(error.localizedDescription)")
                }
            }
            return
        }
        switch activeSide {
        case .local:
            break
        case .remote:
            guard remotePanel.isConnected,
                  let item = remotePanel.selectedItems.first(where: { !$0.isDirectory }) else { return }
            let session = remotePanel.session
            Task {
                do {
                    let copy = try await session.downloadPreviewCopy(of: item.path)
                    try await editor.open(copy)
                } catch {
                    remotePanel.error = RemoteOperationError(message: "Cannot view \(item.name): \(error.localizedDescription)")
                }
            }
        }
    }

    // MARK: - Quick view, Compare & Sync, batch rename, edit

    /// The active panel's first selected item, for the quick view.
    private var quickViewTarget: QuickViewTarget {
        if let local = activeLocal {
            guard let item = local.selectedItems.first else { return .nothing }
            let stamp = "\(item.size ?? -1):\(item.modifiedAt?.timeIntervalSince1970 ?? 0)"
            return .local(item.url, isDirectory: item.isDirectory, stamp: stamp)
        }
        switch activeSide {
        case .local:
            return .nothing
        case .remote:
            guard remotePanel.isConnected, let item = remotePanel.selectedItems.first else { return .nothing }
            return .remote(remotePanel.session, path: item.path, isDirectory: item.isDirectory, size: item.size,
                           stamp: "\(item.size ?? -1):\(item.modifiedRaw)")
        }
    }

    private func showFolderSync() {
        if rightIsLocal {
            let (left, right) = (localPanel.currentURL, rightLocalPanel.currentURL)
            // One folder inside the other: the inner one would show up as an extra item of the outer one.
            guard !LocalCopy.contains(left, right), !LocalCopy.contains(right, left) else {
                localPanel.error = LocalOperationError(message: "These folders are the same, or one is inside the other, "
                    + "so they cannot be synchronized. Open two separate folders.")
                return
            }
            folderSync = FolderSyncRequest(localRoot: left, target: .local(right))
            return
        }
        guard remotePanel.isConnected else {
            remotePanel.error = RemoteOperationError(message: "Connect to a site first: the local folder is compared with the remote one.")
            return
        }
        folderSync = FolderSyncRequest(localRoot: localPanel.currentURL,
                                       target: .server(remotePanel.session, remotePanel.currentPath))
    }

    /// Runs an approved synchronization: local deletes to the Trash, remote deletes to the server
    /// trash (one Undo step), transfers through the queue.
    private func runSync(_ plan: FolderSync.Plan, request: FolderSyncRequest, exclude: [String]) {
        let session: SSHSession
        let remoteRoot: String
        switch request.target {
        case .local(let rightRoot):
            runLocalSync(plan, left: request.localRoot, right: rightRoot, exclude: exclude)
            return
        case .server(let syncSession, let path):
            session = syncSession
            remoteRoot = path
        }
        guard session === remotePanel.session, remotePanel.isConnected else {
            remotePanel.error = RemoteOperationError(message: "The connection changed before the synchronization started. Nothing was changed.")
            return
        }
        var localErrors: [String] = []
        for relative in plan.deleteLocal {
            let url = request.localRoot.appendingPathComponent(relative)
            do {
                try FileManager.default.trashItem(at: url, resultingItemURL: nil)
            } catch {
                localErrors.append("\(url.path): \(TransferQueue.describe(error))")
            }
        }
        if !plan.deleteLocal.isEmpty { localPanel.reload() }
        if !localErrors.isEmpty {
            localPanel.error = LocalOperationError(message: "Cannot move to the Trash:\n" + localErrors.joined(separator: "\n"))
        }
        let compress = transferSettings.compressFolderTransfers
        for transfer in plan.uploads {
            transferQueue.enqueueUpload(
                session: session,
                site: remotePanel.profile,
                localURL: request.localRoot.appendingPathComponent(transfer.path),
                remotePath: RemotePath.join(remoteRoot, transfer.path),
                isDirectory: transfer.isDirectory,
                compress: compress,
                exclude: transfer.isDirectory ? exclude : []
            ) { scheduleReload(remote: true) }
        }
        for transfer in plan.downloads {
            transferQueue.enqueueDownload(
                session: session,
                site: remotePanel.profile,
                remotePath: RemotePath.join(remoteRoot, transfer.path),
                localURL: request.localRoot.appendingPathComponent(transfer.path),
                remoteSize: transfer.isDirectory ? nil : transfer.size,
                isDirectory: transfer.isDirectory,
                compress: compress,
                exclude: transfer.isDirectory ? exclude : []
            ) { scheduleReload(local: true) }
        }
        guard !plan.deleteRemote.isEmpty else { return }
        let paths = plan.deleteRemote.map { RemotePath.join(remoteRoot, $0) }
        let title = paths.count == 1
            ? "Sync: delete \((paths[0] as NSString).lastPathComponent)"
            : "Sync: delete \(paths.count) items"
        Task {
            let errors = await remotePanel.trashPaths(paths, title: title, on: session)
            guard session === remotePanel.session else { return }
            await remotePanel.reload()
            if !errors.isEmpty {
                remotePanel.error = RemoteOperationError(message: errors.joined(separator: "\n"))
            }
        }
    }

    /// Compare & Sync of two local folders: "uploads" copy left → right, "downloads" right → left,
    /// deletes go to the Trash.
    private func runLocalSync(_ plan: FolderSync.Plan, left: URL, right: URL, exclude: [String]) {
        var errors: [String] = []
        for (root, relatives) in [(left, plan.deleteLocal), (right, plan.deleteRemote)] {
            for relative in relatives {
                let url = root.appendingPathComponent(relative)
                do {
                    try FileManager.default.trashItem(at: url, resultingItemURL: nil)
                } catch {
                    errors.append("\(url.path): \(TransferQueue.describe(error))")
                }
            }
        }
        if !plan.deleteLocal.isEmpty || !plan.deleteRemote.isEmpty {
            localPanel.reload()
            rightLocalPanel.reload()
        }
        if !errors.isEmpty {
            localPanel.error = LocalOperationError(message: "Cannot move to the Trash:\n" + errors.joined(separator: "\n"))
        }
        for (transfers, from, to, reloadRight) in [(plan.uploads, left, right, true), (plan.downloads, right, left, false)] {
            for transfer in transfers {
                transferQueue.enqueueLocalCopy(
                    from: from.appendingPathComponent(transfer.path),
                    to: to.appendingPathComponent(transfer.path),
                    isDirectory: transfer.isDirectory,
                    exclude: transfer.isDirectory ? exclude : []
                ) { scheduleReload(local: !reloadRight, remote: reloadRight) }
            }
        }
    }

    /// Reloads the panels once finished transfers pause (or every second during a long run),
    /// instead of once per file: thousands of files would list the folders thousands of times. `remote` is
    /// the right panel, whether it shows a server or this Mac.
    private func scheduleReload(local: Bool = false, remote: Bool = false) {
        reloadThrottle.request(local: local, remote: remote) { [localPanel, remotePanel, rightLocalPanel] reloadLocal, reloadRemote in
            if reloadLocal { localPanel.reload() }
            if reloadRemote {
                rightLocalPanel.reload()
                Task { await remotePanel.reload() }
            }
        }
    }

    /// Opens the Permissions dialog for the selection of one panel (symbolic links are left out).
    private func showPermissions(_ side: PanelSide) {
        activeSide = side
        if let local = localModel(side) {
            let (targets, skipped) = local.permissionTargets()
            guard !targets.isEmpty else {
                local.error = LocalOperationError(message: skipped > 0
                    ? "Symbolic links have no permissions of their own; change them on the target instead."
                    : "Select the items whose permissions to change first.")
                return
            }
            let names = targets.map { ($0.path as NSString).lastPathComponent }
            permissions = PermissionsRequest(side: side, targets: targets,
                                             message: FilePermissions.message(names: names, skippedLinks: skipped))
            return
        }
        switch side {
        case .local:
            break
        case .remote:
            guard remotePanel.isConnected else { return }
            let (targets, skipped) = remotePanel.permissionTargets()
            guard !targets.isEmpty else {
                remotePanel.error = RemoteOperationError(message: skipped > 0
                    ? "Symbolic links have no permissions of their own; change them on the target instead."
                    : "Select the items whose permissions to change first.")
                return
            }
            let names = targets.map { ($0.path as NSString).lastPathComponent }
            permissions = PermissionsRequest(side: .remote, targets: targets,
                                             message: FilePermissions.message(names: names, skippedLinks: skipped)
                                                 + " You can undo this with Undo (⌥⌘Z).")
        }
    }

    private func applyPermissions(_ mode: Int, request: PermissionsRequest) {
        if let local = localModel(request.side) {
            local.changePermissions(request.targets, to: mode)
        } else {
            Task { await remotePanel.changePermissions(request.targets, to: mode) }
        }
    }

    private func showBatchRename() {
        if let local = activeLocal {
            let selected = local.selectedItems
            guard !selected.isEmpty else {
                local.error = LocalOperationError(message: "Select the items to rename first.")
                return
            }
            let folder = local.currentURL.path
            let chosen = Set(selected.map(\.name))
            let names = ((try? FileManager.default.contentsOfDirectory(atPath: folder)) ?? []).filter { !chosen.contains($0) }
            let paths = selected.map { $0.url.path }
            batchRename = BatchRenameRequest(side: activeSide, isLocal: true, paths: paths,
                                             taken: [RemotePath.parent(of: paths[0]): Set(names)])
            return
        }
        switch activeSide {
        case .local:
            break
        case .remote:
            guard remotePanel.isConnected else { return }
            let selected = remotePanel.selectedItems
            guard !selected.isEmpty else {
                remotePanel.error = RemoteOperationError(message: "Select the items to rename first.")
                return
            }
            let paths = selected.map(\.path)
            // Search results come from many folders; the server refuses taken names anyway.
            var taken: [String: Set<String>] = [:]
            if remotePanel.search == nil {
                let chosen = Set(paths)
                taken[remotePanel.currentPath] = Set(remotePanel.items.filter { !chosen.contains($0.path) }.map(\.name))
            }
            batchRename = BatchRenameRequest(side: .remote, isLocal: false, paths: paths, taken: taken)
        }
    }

    private func renameBatch(_ rows: [BatchRename.Row], side: PanelSide) {
        guard let local = localModel(side) else {
            Task { await remotePanel.renameBatch(rows) }
            return
        }
        Task {
            let tag = String(UUID().uuidString.replacingOccurrences(of: "-", with: "").prefix(8)).lowercased()
            let outcome = await BatchRename.execute(rows, tag: tag) { BatchRename.renameLocal($0) }
            local.reload()
            if !outcome.errors.isEmpty {
                local.error = LocalOperationError(message: "Some items were not renamed:\n" + outcome.errors.joined(separator: "\n"))
            }
        }
    }

    /// F4: local files open in the editor as they are; a remote file is downloaded, opened, and
    /// uploaded again whenever the editor saves it.
    private func editSelectedFile() {
        guard activeLocal == nil else {
            viewSelectedFile()
            return
        }
        guard remotePanel.isConnected, let item = remotePanel.selectedItems.first(where: { !$0.isDirectory }) else { return }
        let session = remotePanel.session
        let editor = EditorSettings.shared
        if let copy = remoteEdits.openCopy(of: item.path, on: session) {
            Task {
                do {
                    try await editor.open(copy)
                } catch {
                    remotePanel.error = RemoteOperationError(message: "Cannot open \(item.name): \(error.localizedDescription)")
                }
            }
            return
        }
        Task {
            let file: EditedFile
            do {
                let copy = try await session.downloadEditCopy(of: item.path)
                file = EditedFile(remotePath: item.path, local: copy, remoteStamp: await session.fileStamp(at: item.path))
            } catch {
                remotePanel.error = RemoteOperationError(message: "Cannot edit \(item.name): \(error.localizedDescription)")
                return
            }
            do {
                try await editor.open(file.local)
            } catch {
                file.removeCopy()
                remotePanel.error = RemoteOperationError(message: "Cannot open \(item.name): \(error.localizedDescription)")
                return
            }
            remoteEdits.add(file, session: session)
        }
    }

    private func refreshActivePanel() {
        if let local = activeLocal {
            local.reload()
        } else {
            Task { await remotePanel.refresh() }
        }
    }

    private func renameActiveSelection() {
        if let local = activeLocal {
            guard let item = local.selectedItems.first else { return }
            dialogText = item.name
            pendingDialog = PendingDialog(kind: .renameLocal, title: "Rename", message: "Enter a new name for \(item.name).",
                                          confirmTitle: "Rename", side: activeSide)
            return
        }
        switch activeSide {
        case .local:
            break
        case .remote:
            guard let item = remotePanel.selectedItems.first else { return }
            // Search results show a path below the searched folder; only the last part is renamed.
            let name = (item.path as NSString).lastPathComponent
            dialogText = name
            pendingDialog = PendingDialog(kind: .renameRemote, title: "Rename", message: "Enter a new name for \(name).", confirmTitle: "Rename")
        }
    }

    private func newFolderInActivePanel() {
        if let local = activeLocal {
            dialogText = "New Folder"
            pendingDialog = PendingDialog(kind: .newFolderLocal, title: "New Folder", message: "Create a folder in \(local.currentURL.path).",
                                          confirmTitle: "Create", side: activeSide)
            return
        }
        switch activeSide {
        case .local:
            break
        case .remote:
            guard remotePanel.isConnected else { return }
            dialogText = "New Folder"
            pendingDialog = PendingDialog(kind: .newFolderRemote, title: "New Folder", message: "Create a folder in \(remotePanel.currentPath).", confirmTitle: "Create")
        }
    }

    private func newFileInActivePanel() {
        if let local = activeLocal {
            dialogText = "New File.txt"
            pendingDialog = PendingDialog(kind: .newFileLocal, title: "New File", message: "Create an empty file in \(local.currentURL.path).",
                                          confirmTitle: "Create", side: activeSide)
            return
        }
        guard activeSide == .remote, remotePanel.isConnected else { return }
        dialogText = "New File.txt"
        pendingDialog = PendingDialog(kind: .newFileRemote, title: "New File", message: "Create an empty file in \(remotePanel.currentPath).",
                                      confirmTitle: "Create")
    }

    private func deleteActiveSelection() {
        if let local = activeLocal {
            local.deleteSelected()
        } else {
            Task { await remotePanel.deleteSelected() }
        }
    }

    private func confirm(_ dialog: PendingDialog) {
        switch dialog.kind {
        case .renameLocal: localModel(dialog.side)?.renameSelected(to: dialogText)
        case .newFolderLocal: localModel(dialog.side)?.createFolder(named: dialogText)
        case .renameRemote: Task { await remotePanel.renameSelected(to: dialogText) }
        case .newFolderRemote: Task { await remotePanel.createFolder(named: dialogText) }
        case .newFileLocal: localModel(dialog.side)?.createFile(named: dialogText)
        case .newFileRemote: Task { await remotePanel.createFile(named: dialogText) }
        }
        pendingDialog = nil
    }

    private func uploadItems(_ items: [LocalFileItem], move: Bool) {
        uploadLocalPaths(items.map { .init(path: $0.url.path, isDirectory: $0.isDirectory) }, move: move)
    }

    private func downloadItems(_ items: [RemoteFileItem], move: Bool) {
        downloadRemotePaths(items.map { .init(path: $0.path, isDirectory: $0.isDirectory, size: $0.size) }, move: move)
    }

    /// Shared by Copy/Move from the local panel and dropping local rows onto the remote panel.
    private func uploadLocalPaths(_ entries: [LocalDragPayload.Entry], move: Bool = false) {
        guard remotePanel.isConnected, !entries.isEmpty else { return }
        let base = remotePanel.currentPath
        uploadTo(entries.map { entry in
            let url = URL(fileURLWithPath: entry.path)
            return UploadCandidate(localURL: url, isDirectory: entry.isDirectory,
                                   remotePath: RemotePath.join(base, url.lastPathComponent))
        }, move: move)
    }

    /// Checks which remote targets exist, then proposes the uploads.
    private func uploadTo(_ candidates: [UploadCandidate], move: Bool) {
        guard remotePanel.isConnected, !candidates.isEmpty else { return }
        let session = remotePanel.session
        Task {
            let kinds: [RemoteItemKind]
            do {
                kinds = try await session.itemKinds(candidates.map(\.remotePath))
            } catch {
                guard session === remotePanel.session else { return }
                remotePanel.error = RemoteOperationError(message: error.localizedDescription)
                return
            }
            guard session === remotePanel.session else { return }
            var items: [PlannedTransfer] = []
            var mismatched: [String] = []
            for (candidate, kind) in zip(candidates, kinds) {
                let name = (candidate.remotePath as NSString).lastPathComponent
                let existing = kind == .missing ? nil : kind == .directory
                // A file and a folder with the same name cannot replace each other; scp would nest one inside the other.
                if let existing, existing != candidate.isDirectory {
                    mismatched.append(name)
                    continue
                }
                items.append(PlannedTransfer(
                    name: name,
                    localURL: candidate.localURL,
                    remotePath: candidate.remotePath,
                    isDirectory: candidate.isDirectory,
                    remoteSize: nil,
                    exists: existing != nil,
                    exclude: candidate.exclude
                ))
            }
            propose(TransferPlan(route: .upload(session), move: move, items: items, mismatched: mismatched))
        }
    }

    /// Shared by Copy/Move from the remote panel and dropping remote rows onto the local panel.
    private func downloadRemotePaths(_ entries: [RemoteDragPayload.Entry], move: Bool = false) {
        guard remotePanel.isConnected, !entries.isEmpty else { return }
        let folder = localPanel.currentURL
        downloadTo(entries.map { entry in
            DownloadCandidate(remotePath: entry.path, isDirectory: entry.isDirectory, size: entry.size,
                              localURL: folder.appendingPathComponent((entry.path as NSString).lastPathComponent))
        }, move: move)
    }

    /// Checks which local targets exist, then proposes the downloads.
    private func downloadTo(_ candidates: [DownloadCandidate], move: Bool) {
        guard remotePanel.isConnected, !candidates.isEmpty else { return }
        var items: [PlannedTransfer] = []
        var mismatched: [String] = []
        for candidate in candidates {
            let name = (candidate.remotePath as NSString).lastPathComponent
            var isDirectory: ObjCBool = false
            let exists = FileManager.default.fileExists(atPath: candidate.localURL.path, isDirectory: &isDirectory)
            if exists, isDirectory.boolValue != candidate.isDirectory {
                mismatched.append(name)
                continue
            }
            items.append(PlannedTransfer(
                name: name,
                localURL: candidate.localURL,
                remotePath: candidate.remotePath,
                isDirectory: candidate.isDirectory,
                remoteSize: candidate.size,
                exists: exists,
                exclude: candidate.exclude
            ))
        }
        propose(TransferPlan(route: .download(remotePanel.session), move: move, items: items, mismatched: mismatched))
    }

    /// Starts conflict-free plans immediately; otherwise asks before anything is replaced.
    /// While one question is open, later plans wait their turn.
    private func propose(_ plan: TransferPlan) {
        if overwritePlan != nil || reviewingPlan != nil {
            queuedPlans.append(plan)
            return
        }
        if plan.conflicts.isEmpty {
            if !plan.mismatched.isEmpty { reportSkipped(plan) }
            start(plan, includingExisting: false)
        } else {
            overwritePlan = plan
        }
    }

    /// Configuration files an upload would replace on the server, for the review (at most 4).
    private func reviewPairs(_ plan: TransferPlan) -> [(local: PreviewFile, server: PreviewFile)] {
        guard case .upload(let session) = plan.route else { return [] }
        let pairs: [(local: PreviewFile, server: PreviewFile)] = plan.conflicts
            .filter { !$0.isDirectory && AIPreview.isConfigName($0.name) }
            .map { (local: PreviewFile.local($0.localURL), server: PreviewFile.remote(session, $0.remotePath)) }
            .filter { !previewExcluded($0.local) && !previewExcluded($0.server) }
        return Array(pairs.prefix(4))
    }

    private func canReview(_ plan: TransferPlan) -> Bool {
        !reviewPairs(plan).isEmpty && (try? AssistantSettings.model(for: .preview, policy: remotePanel.profile?.aiPolicy ?? .any)) != nil
    }

    /// Opens the review; the overwrite question returns when it closes, and later plans keep waiting.
    private func review(_ plan: TransferPlan) {
        let pairs = reviewPairs(plan)
        reviewingPlan = plan
        overwritePlan = nil
        // Let the alert close before the sheet opens.
        Task {
            aiPreview = AIPreviewRequest(mode: .review(pairs), afterClose: {
                reviewingPlan = nil
                Task { propose(plan) }
            })
        }
    }

    /// Closes the overwrite question and asks the next waiting one.
    private func overwriteAnswered() {
        overwritePlan = nil
        guard !queuedPlans.isEmpty else { return }
        let next = queuedPlans.removeFirst()
        // Let the current alert close before the next one opens.
        Task { propose(next) }
    }

    private func start(_ plan: TransferPlan, includingExisting: Bool) {
        let session: SSHSession
        switch plan.route {
        case .local(let side), .within(let side):
            startLocal(plan, into: side, includingExisting: includingExisting)
            return
        case .upload(let planSession), .download(let planSession):
            session = planSession
        }
        // The user may have reconnected elsewhere while the question was open.
        guard session === remotePanel.session, remotePanel.isConnected else {
            if !plan.items.isEmpty {
                remotePanel.error = RemoteOperationError(message: "The connection changed before the transfer started. Nothing was transferred.")
            }
            return
        }
        for item in plan.items where includingExisting || !item.exists {
            switch plan.route {
            case .local, .within:
                break
            case .upload:
                transferQueue.enqueueUpload(
                    session: session,
                    site: remotePanel.profile,
                    localURL: item.localURL,
                    remotePath: item.remotePath,
                    isDirectory: item.isDirectory,
                    moveSource: plan.move,
                    compress: transferSettings.compressFolderTransfers,
                    exclude: item.exclude
                ) {
                    scheduleReload(local: plan.move, remote: true)
                }
            case .download:
                transferQueue.enqueueDownload(
                    session: session,
                    site: remotePanel.profile,
                    remotePath: item.remotePath,
                    localURL: item.localURL,
                    remoteSize: item.remoteSize,
                    isDirectory: item.isDirectory,
                    moveSource: plan.move,
                    compress: transferSettings.compressFolderTransfers,
                    exclude: item.exclude
                ) {
                    scheduleReload(local: true, remote: plan.move)
                }
            }
        }
    }

    /// Local copies between the two panels; the right panel may have gone back to a server
    /// while the question was open.
    private func startLocal(_ plan: TransferPlan, into side: PanelSide, includingExisting: Bool) {
        let within: Bool
        if case .within = plan.route { within = true } else { within = false }
        guard localModel(side) != nil, within || localModel(side.other) != nil else {
            if !plan.items.isEmpty {
                remotePanel.error = RemoteOperationError(message: "The right panel no longer shows this Mac. Nothing was copied.")
            }
            return
        }
        for item in plan.items where includingExisting || !item.exists {
            guard let from = item.source else { continue }
            transferQueue.enqueueLocalCopy(from: from, to: item.localURL, isDirectory: item.isDirectory,
                                           moveSource: plan.move) {
                if within {
                    // The other local panel may show the folder the items went to.
                    scheduleReload(local: true, remote: rightIsLocal)
                    return
                }
                // The right panel counts as "remote" here; the left one as "local".
                let right = side == .remote
                scheduleReload(local: right ? plan.move : true, remote: right ? true : plan.move)
            }
        }
    }

    private func reportSkipped(_ plan: TransferPlan) {
        let message = "Skipped \(Self.nameList(plan.mismatched)): the destination already has a "
            + "file where a folder would go, or a folder where a file would go."
        switch plan.route {
        case .upload: remotePanel.error = RemoteOperationError(message: message)
        case .download: localPanel.error = LocalOperationError(message: message)
        case .local(let side), .within(let side): (localModel(side) ?? localPanel).error = LocalOperationError(message: message)
        }
    }

    private func overwriteTitle(_ plan: TransferPlan) -> String {
        let conflicts = plan.conflicts
        if conflicts.count == 1, let item = conflicts.first {
            return item.isDirectory ? "Folder \"\(item.name)\" already exists" : "\"\(item.name)\" already exists"
        }
        return "\(conflicts.count) items already exist"
    }

    private func overwriteMessage(_ plan: TransferPlan) -> String {
        let conflicts = plan.conflicts
        // Command-bar plans may target any folder, so name the one the conflicts are in.
        let isUpload: Bool
        if case .upload = plan.route { isUpload = true } else { isUpload = false }
        let folders = Set(conflicts.map { item in
            isUpload ? RemotePath.parent(of: item.remotePath) : item.localURL.deletingLastPathComponent().path
        })
        let folder = folders.count == 1 ? "in \(folders.first!)" : "in their destination folders"
        let place = isUpload ? "on the server \(folder)" : folder
        var lines = ["Already \(place): \(Self.nameList(conflicts.map(\.name)))."]
        lines.append("Overwriting replaces existing files and cannot be undone.")
        if conflicts.contains(where: \.isDirectory) {
            lines.append("Existing folders are merged: files with the same names inside them are replaced.")
        }
        let fresh = plan.items.count - conflicts.count
        if fresh > 0 {
            lines.append("Skip Existing transfers only the \(fresh) new item\(fresh == 1 ? "" : "s").")
        }
        if !plan.mismatched.isEmpty {
            lines.append("Always skipped (file/folder type differs): \(Self.nameList(plan.mismatched)).")
        }
        if plan.move {
            lines.append("Moved sources are removed only after their copy is verified; skipped items stay where they are.")
        }
        switch plan.route {
        case .local, .within:
            if plan.move { lines.append("Moved items go to the Trash after they are copied.") }
        case .upload, .download:
            break
        }
        return lines.joined(separator: "\n\n")
    }

    private static func nameList(_ names: [String]) -> String {
        let shown = names.prefix(5).joined(separator: ", ")
        return names.count > 5 ? "\(shown) and \(names.count - 5) more" : shown
    }

    // MARK: - Explain

    /// Opens the Explain sheet; remote failures carry the site (never its password).
    private func explain(title: String, message: String, remote: Bool) {
        let profile = remote ? remotePanel.profile : nil
        // The message may go to a model, so excluded paths in it are hidden (in the sheet too).
        let homes = [FileManager.default.homeDirectoryForCurrentUser.path] + (remotePanel.home.map { [$0] } ?? [])
        let message = AIExclusions.current().redact(message, homes: homes)
        let report = ErrorHelp.Report(title: title, message: message, site: profile.map(ErrorHelp.siteSummary),
                                      host: profile?.host, policy: profile?.aiPolicy ?? .any)
        // Let a closing alert finish before the sheet opens.
        Task { explainReport = report }
    }

    // MARK: - Smart search and AI preview

    private func showSmartSearch() {
        guard remotePanel.isConnected else {
            remotePanel.error = RemoteOperationError(message: "Connect to a server first: smart search looks for files on the server.")
            return
        }
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.dateFormat = "yyyy-MM-dd HH:mm (EEEE, 'UTC'xxx)"
        let now = Date()
        let folder = remotePanel.currentPath
        guard !AIExclusions.current().excludes(folder, home: remotePanel.home) else {
            remotePanel.error = RemoteOperationError(message: "This folder is on the AI exclusion list in Settings, so it is not described to the model. Open another folder first.")
            return
        }
        // The sheet looks up the real home folder when it starts; the panel folder stands in.
        let context = SmartSearch.Context(
            now: formatter.string(from: now),
            nowEpoch: Int64(now.timeIntervalSince1970),
            utcOffsetMinutes: TimeZone.current.secondsFromGMT(for: now) / 60,
            language: ClaudeAPI.userLanguage,
            site: remotePanel.profile?.subtitle ?? "",
            home: remotePanel.home ?? folder,
            folder: folder
        )
        smartSearch = SmartSearchRequest(context: context, session: remotePanel.session)
    }

    private func runSmartSearch(_ plan: SmartSearch.Plan, request: String, session: SSHSession) {
        guard session === remotePanel.session, remotePanel.isConnected else {
            remotePanel.error = RemoteOperationError(message: "The connection changed after the search was prepared. Nothing was searched.")
            return
        }
        activeSide = .remote
        Task { await remotePanel.runSearch(plan.query, title: "“\(request)”", limit: SmartSearch.resultLimit) }
    }

    private func searchContext(home: String?, folder: String) -> SmartSearch.Context {
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.dateFormat = "yyyy-MM-dd HH:mm (EEEE, 'UTC'xxx)"
        let now = Date()
        return SmartSearch.Context(now: formatter.string(from: now), nowEpoch: Int64(now.timeIntervalSince1970),
                                   utcOffsetMinutes: TimeZone.current.secondsFromGMT(for: now) / 60,
                                   language: ClaudeAPI.userLanguage, site: remotePanel.profile?.subtitle ?? "",
                                   home: home ?? folder, folder: folder)
    }

    /// "What takes space?" and "Duplicates and junk": approved items go to the server trash.
    private func showCleanup(_ mode: Cleanup.Mode) {
        guard remotePanel.isConnected else {
            remotePanel.error = RemoteOperationError(message: "Connect to a server first.")
            return
        }
        cleanup = CleanupRequest(mode: mode, session: remotePanel.session, folder: remotePanel.currentPath,
                                 home: remotePanel.home,
                                 utcOffsetMinutes: TimeZone.current.secondsFromGMT(for: Date()) / 60)
    }

    private func trashCleanup(_ paths: [String], title: String, session: SSHSession) {
        guard session === remotePanel.session, remotePanel.isConnected else {
            remotePanel.error = RemoteOperationError(message: "The connection changed after the scan. Nothing was deleted.")
            return
        }
        let panel = remotePanel
        Task {
            let errors = await panel.trashPaths(paths, title: title, on: session)
            _ = await panel.reload()
            if !errors.isEmpty { panel.error = RemoteOperationError(message: errors.joined(separator: "\n")) }
        }
    }

    /// Built-in summary and tips of this window's activity, and the filtered text the model gets
    /// only when its button is pressed.
    private func makeActivitySummary() -> ActivitySummaryRequest {
        let context = ActivitySummary.Context(
            parallel: transferSettings.parallelTransfers,
            compress: transferSettings.compressFolderTransfers,
            host: remotePanel.profile?.host,
            exclusions: AIExclusions.current(),
            localHome: FileManager.default.homeDirectoryForCurrentUser.path,
            remoteHome: remotePanel.home
        )
        let records = transferQueue.history
        let journal = remotePanel.journal.entries
        let summary = ActivitySummary.summarize(records, journal: journal, context: context)
        let prompt = ActivitySummary.prompt(summary, records: records, journal: journal, context: context,
                                            language: ClaudeAPI.userLanguage)
        return ActivitySummaryRequest(summary: summary, prompt: prompt,
                                      policy: remotePanel.isConnected ? remotePanel.profile?.aiPolicy ?? .any : .any)
    }

    private func showLogWindow() {
        guard remotePanel.isConnected else {
            remotePanel.error = RemoteOperationError(message: "Connect to a server first.")
            return
        }
        logWindow = LogWindowRequest(context: searchContext(home: remotePanel.home, folder: remotePanel.currentPath),
                                     session: remotePanel.session)
    }

    /// Compare uses the file selected in the other panel, or one with the same name in its folder.
    private func showAIPreview() {
        let connected = remotePanel.isConnected
        let session = remotePanel.session
        let activeModel = activeLocal
        let many: [PreviewFile]
        if let activeModel {
            many = activeModel.selectedItems.filter { !$0.isDirectory }.map { PreviewFile.local($0.url) }
        } else if connected {
            many = remotePanel.selectedItems.filter { !$0.isDirectory }.map { PreviewFile.remote(session, $0.path) }
        } else {
            many = []
        }
        if many.count > 1 {
            showManyPreview(many)
            return
        }
        if let activeModel {
            guard let item = activeModel.selectedItems.first(where: { !$0.isDirectory }) else {
                activeModel.error = LocalOperationError(message: "Select a file first.")
                return
            }
            var counterpart: PreviewFile?
            if let other = localModel(activeSide.other) {
                counterpart = localCounterpart(named: item.name, in: other).map { .local($0) }
            } else if connected {
                let selected = remotePanel.selectedItems
                let path = selected.count == 1 && !selected[0].isDirectory
                    ? selected[0].path
                    : remotePanel.items.first { !$0.isDirectory && $0.name == item.name }?.path
                counterpart = path.map { .remote(session, $0) }
            }
            openAIPreview(.local(item.url), counterpart: counterpart)
            return
        }
        guard connected, let item = remotePanel.selectedItems.first(where: { !$0.isDirectory }) else {
            remotePanel.error = RemoteOperationError(message: "Select a file first.")
            return
        }
        let counterpart = localCounterpart(named: (item.path as NSString).lastPathComponent, in: localPanel)
        openAIPreview(.remote(session, item.path), counterpart: counterpart.map { .local($0) })
    }

    /// The file selected in a local panel, or one named `name` in its folder.
    private func localCounterpart(named name: String, in panel: LocalPanelModel) -> URL? {
        let selected = panel.selectedItems
        if selected.count == 1, !selected[0].isDirectory { return selected[0].url }
        let url = panel.currentURL.appendingPathComponent(name)
        var isDirectory: ObjCBool = false
        guard FileManager.default.fileExists(atPath: url.path, isDirectory: &isDirectory), !isDirectory.boolValue else { return nil }
        return url
    }

    /// Excluded files are never read for the model; an excluded counterpart is just not offered.
    private func openAIPreview(_ file: PreviewFile, counterpart: PreviewFile?) {
        let exclusions = AIExclusions.current()
        let localHome = FileManager.default.homeDirectoryForCurrentUser.path
        let excluded: (PreviewFile) -> Bool = { file in
            switch file {
            case .local(let url): return exclusions.excludes(url.path, home: localHome)
            case .remote(_, let path): return exclusions.excludes(path, home: remotePanel.home)
            }
        }
        if excluded(file) {
            let message = "\(file.name) is on the AI exclusion list in Settings, so stscp does not send it to the model."
            if case .local = file {
                (activeLocal ?? localPanel).error = LocalOperationError(message: message)
            } else {
                remotePanel.error = RemoteOperationError(message: message)
            }
            return
        }
        aiPreview = AIPreviewRequest(mode: .single(file, counterpart: counterpart.flatMap { excluded($0) ? nil : $0 }))
    }

    /// Whether a file is on the AI exclusion list (home of its own side).
    private func previewExcluded(_ file: PreviewFile) -> Bool {
        let exclusions = AIExclusions.current()
        switch file {
        case .local(let url):
            return exclusions.excludes(url.path, home: FileManager.default.homeDirectoryForCurrentUser.path)
        case .remote(_, let path):
            return exclusions.excludes(path, home: remotePanel.home)
        }
    }

    /// Several selected files: questions about all of them together.
    private func showManyPreview(_ files: [PreviewFile]) {
        let allowed = files.filter { !previewExcluded($0) }
        let leftOut = files.filter { previewExcluded($0) }.map(\.name)
        let message: String
        if allowed.count > AIPreview.maxFiles {
            message = "Select at most \(AIPreview.maxFiles) files to ask about them together."
        } else if allowed.count < 2 {
            message = "The selected files are on the AI exclusion list in Settings, so stscp does not send them to the model."
        } else {
            aiPreview = AIPreviewRequest(mode: .many(allowed, leftOut: leftOut))
            return
        }
        if let local = activeLocal {
            local.error = LocalOperationError(message: message)
        } else {
            remotePanel.error = RemoteOperationError(message: message)
        }
    }

    // MARK: - Command bar

    private func showCommandBar() {
        commandBar = CommandBarRequest(context: agentContext(), session: remotePanel.session,
                                       isConnected: remotePanel.isConnected)
    }

    private func agentContext() -> CommandAgent.Context {
        let formatter = DateFormatter()
        formatter.locale = Locale(identifier: "en_US_POSIX")
        formatter.dateFormat = "yyyy-MM-dd HH:mm (EEEE, 'UTC'xxx)"
        let fileManager = FileManager.default
        let places: [(String, FileManager.SearchPathDirectory)] = [
            ("Desktop", .desktopDirectory), ("Documents", .documentDirectory), ("Downloads", .downloadsDirectory),
            ("Pictures", .picturesDirectory), ("Music", .musicDirectory), ("Movies", .moviesDirectory),
        ]
        let localPlaces = places.compactMap { name, directory -> (String, String)? in
            guard let url = fileManager.urls(for: directory, in: .userDomainMask).first,
                  fileManager.fileExists(atPath: url.path) else { return nil }
            return (name, url.path)
        }
        var remote: CommandAgent.RemoteContext?
        if remotePanel.isConnected {
            let folder = remotePanel.currentPath
            // The command bar looks up the real home folder when it starts; the panel folder stands in.
            remote = CommandAgent.RemoteContext(site: remotePanel.profile?.subtitle ?? "", home: remotePanel.home ?? folder,
                                                folder: folder,
                                                selection: remotePanel.selectedItems.map(\.path))
        }
        return CommandAgent.Context(
            now: formatter.string(from: Date()),
            language: ClaudeAPI.userLanguage,
            localHome: fileManager.homeDirectoryForCurrentUser.path,
            localPlaces: localPlaces,
            localFolder: localPanel.currentURL.path,
            localSelection: localPanel.selectedItems.map { $0.url.path },
            remote: remote,
            // The command bar knows the left folder and the server; "This Mac" on the right is not described.
            active: activeSide == .local || rightIsLocal ? .local : .remote,
            exclusions: AIExclusions.current()
        )
    }

    /// Runs the approved actions: deletions at once, transfers through the queue (and its
    /// overwrite question). Missing destination folders are created first.
    private func runPlan(_ items: [CommandAgent.PlanItem], session: SSHSession) {
        let needsServer = items.contains { $0.kind != .deleteLocal }
        if needsServer, session !== remotePanel.session || !remotePanel.isConnected {
            remotePanel.error = RemoteOperationError(message: "The connection changed after the plan was made. Nothing was done.")
            return
        }
        let fileManager = FileManager.default
        var trashErrors: [String] = []
        var trashed = false
        for item in items where item.kind == .deleteLocal {
            do {
                try fileManager.trashItem(at: URL(fileURLWithPath: item.source), resultingItemURL: nil)
                trashed = true
            } catch {
                trashErrors.append("\(item.source): \(TransferQueue.describe(error))")
            }
        }
        if trashed { localPanel.reload() }

        var downloads: [Bool: [DownloadCandidate]] = [:]
        var folderErrors: [String] = []
        for item in items where item.kind == .download {
            guard let folder = item.destinationFolder, let destination = item.destination else { continue }
            do {
                try fileManager.createDirectory(atPath: folder, withIntermediateDirectories: true)
            } catch {
                folderErrors.append("\(folder): \(TransferQueue.describe(error))")
                continue
            }
            downloads[item.isMove, default: []].append(DownloadCandidate(
                remotePath: item.source, isDirectory: item.isDirectory, size: item.size,
                localURL: URL(fileURLWithPath: destination), exclude: item.exclude))
        }
        let localErrors = (trashErrors.isEmpty ? [] : ["Cannot move to the Trash:"] + trashErrors)
            + (folderErrors.isEmpty ? [] : ["Cannot create the destination folder:"] + folderErrors)
        if !localErrors.isEmpty {
            localPanel.error = LocalOperationError(message: localErrors.joined(separator: "\n"))
        }
        for move in [false, true] {
            if let candidates = downloads[move] { downloadTo(candidates, move: move) }
        }

        let remoteDeletes = items.filter { $0.kind == .deleteRemote }
        let uploads = items.filter { $0.kind == .upload }
        guard !remoteDeletes.isEmpty || !uploads.isEmpty else { return }
        Task {
            // Plan deletes go to the server trash as one Undo step.
            let title = remoteDeletes.count == 1
                ? "Plan: \(remoteDeletes[0].title)"
                : "Plan: Move \(remoteDeletes.count) items to the server trash"
            var errors = await remotePanel.trashPaths(remoteDeletes.map(\.source), title: title, on: session)
            var failedFolders = Set<String>()
            for folder in Set(uploads.compactMap(\.destinationFolder)).sorted() {
                do {
                    try await session.makeDirectory(folder)
                } catch {
                    errors.append(error.localizedDescription)
                    failedFolders.insert(folder)
                }
            }
            guard session === remotePanel.session else { return }
            if !remoteDeletes.isEmpty { await remotePanel.reload() }
            if !errors.isEmpty {
                remotePanel.error = RemoteOperationError(message: errors.joined(separator: "\n"))
            }
            var batches: [Bool: [UploadCandidate]] = [:]
            for item in uploads {
                guard let destination = item.destination,
                      !(item.destinationFolder.map { failedFolders.contains($0) } ?? false) else { continue }
                batches[item.isMove, default: []].append(UploadCandidate(
                    localURL: URL(fileURLWithPath: item.source), isDirectory: item.isDirectory,
                    remotePath: destination, exclude: item.exclude))
            }
            for move in [false, true] {
                if let candidates = batches[move] { uploadTo(candidates, move: move) }
            }
        }
    }
}

private struct UploadCandidate {
    let localURL: URL
    let isDirectory: Bool
    let remotePath: String
    var exclude: [String] = []
}

private struct DownloadCandidate {
    let remotePath: String
    let isDirectory: Bool
    let size: Int64?
    let localURL: URL
    var exclude: [String] = []
}

/// The command bar opens with a snapshot of both panels, bound to the session it was made for.
private struct SmartSearchRequest: Identifiable {
    let id = UUID()
    let context: SmartSearch.Context
    let session: SSHSession
}

private struct CleanupRequest: Identifiable {
    let id = UUID()
    let mode: Cleanup.Mode
    let session: SSHSession
    let folder: String
    let home: String?
    let utcOffsetMinutes: Int
}

private struct LogWindowRequest: Identifiable {
    let id = UUID()
    let context: SmartSearch.Context
    let session: SSHSession
}

private struct AIPreviewRequest: Identifiable {
    let id = UUID()
    let mode: PreviewMode
    /// Runs after the sheet closes (the overwrite question asks again after a review).
    var afterClose: @MainActor () -> Void = {}
}

private struct CommandBarRequest: Identifiable {
    let id = UUID()
    let context: CommandAgent.Context
    let session: SSHSession
    let isConnected: Bool
}

/// One upload, download or local copy, with whether its destination already exists.
/// A local copy goes from `source` to `localURL` and has no `remotePath`.
private struct PlannedTransfer {
    let name: String
    let localURL: URL
    let remotePath: String
    let isDirectory: Bool
    let remoteSize: Int64?
    let exists: Bool
    /// Folder transfers only: names skipped anywhere inside.
    var exclude: [String] = []
    var source: URL?
}

/// A batch of transfers waiting for overwrite confirmation, bound to the session it was checked
/// against (or, for copies between two local panels, to the panel it copies into).
private struct TransferPlan: Identifiable {
    enum Route {
        case upload(SSHSession)
        case download(SSHSession)
        case local(into: PanelSide)
        /// Moves within the local panel on this side, into one of its folders.
        case within(PanelSide)
    }

    let id = UUID()
    let route: Route
    let move: Bool
    let items: [PlannedTransfer]
    let mismatched: [String]

    var conflicts: [PlannedTransfer] { items.filter(\.exists) }
}

private enum DialogKind {
    case renameLocal
    case renameRemote
    case newFolderLocal
    case newFolderRemote
    case newFileLocal
    case newFileRemote
}

private struct PendingDialog: Identifiable {
    let id = UUID()
    let kind: DialogKind
    let title: String
    let message: String
    let confirmTitle: String
    /// The panel a local dialog acts on (the right one may show this Mac).
    var side: PanelSide = .local
}

private extension CommanderView {
    var showHiddenBinding: Binding<Bool> {
        Binding(
            get: { activeLocal?.showHidden ?? remotePanel.showHidden },
            set: { newValue in
                if let local = activeLocal {
                    local.showHidden = newValue
                    local.reload()
                } else {
                    remotePanel.showHidden = newValue
                    Task { await remotePanel.reload() }
                }
            }
        )
    }

    var localErrorBinding: Binding<LocalOperationError?> {
        Binding(get: { localPanel.error }, set: { localPanel.error = $0 })
    }

    var rightLocalErrorBinding: Binding<LocalOperationError?> {
        Binding(get: { rightLocalPanel.error }, set: { rightLocalPanel.error = $0 })
    }

    var remoteErrorBinding: Binding<RemoteOperationError?> {
        Binding(get: { remotePanel.error }, set: { remotePanel.error = $0 })
    }

    /// Dismissing the question without a button waits for the next save.
    var editConflictBinding: Binding<RemoteEditController.Conflict?> {
        Binding(get: { remoteEdits.conflict }, set: { newValue in
            if newValue == nil, let conflict = remoteEdits.conflict {
                remoteEdits.answer(conflict, upload: false, stop: false)
            }
        })
    }
}

private struct FolderSyncRequest: Identifiable {
    let id = UUID()
    let localRoot: URL
    let target: FolderSyncTarget
}

private struct PermissionsRequest: Identifiable {
    let id = UUID()
    let side: PanelSide
    let targets: [FilePermissions.Target]
    let message: String
}

private struct BatchRenameRequest: Identifiable {
    let id = UUID()
    let side: PanelSide
    /// Local items (left panel, or the right one showing this Mac).
    let isLocal: Bool
    let paths: [String]
    let taken: [String: Set<String>]
}

/// Collects reload requests from finished transfers and runs them once the transfers pause.
@MainActor
private final class ReloadThrottle: ObservableObject {
    private var local = false
    private var remote = false
    private var generation = 0
    private var firstRequest: Date?

    func request(local: Bool, remote: Bool, perform: @escaping @MainActor (Bool, Bool) -> Void) {
        self.local = self.local || local
        self.remote = self.remote || remote
        generation += 1
        let current = generation
        if firstRequest == nil { firstRequest = Date() }
        Task {
            try? await Task.sleep(nanoseconds: 400_000_000)
            // A steady stream of finished files still shows up about once a second.
            let waitedLong = firstRequest.map { Date().timeIntervalSince($0) > 1 } ?? false
            guard current == generation || waitedLong, self.local || self.remote else { return }
            firstRequest = nil
            let (reloadLocal, reloadRemote) = (self.local, self.remote)
            self.local = false
            self.remote = false
            perform(reloadLocal, reloadRemote)
        }
    }
}

/// Lets the toolbar switch between icon-only and icon-with-title labels at run time.
struct AnyLabelStyle: LabelStyle {
    private let make: (Configuration) -> AnyView

    init<S: LabelStyle>(_ style: S) {
        make = { AnyView(style.makeBody(configuration: $0)) }
    }

    func makeBody(configuration: Configuration) -> some View {
        make(configuration)
    }
}

/// A flat function-bar button: no border, an accent tint on hover and when pressed.
private struct FunctionBarButton: View {
    let title: String
    let systemImage: String
    let action: () -> Void
    @State private var isHovered = false

    var body: some View {
        Button(action: action) {
            Label(title, systemImage: systemImage)
                .frame(maxWidth: .infinity)
                .padding(.vertical, 6)
                .contentShape(Rectangle())
        }
        .buttonStyle(FlatBarButtonStyle(isHovered: isHovered))
        .onHover { isHovered = $0 }
    }
}

private struct FlatBarButtonStyle: ButtonStyle {
    let isHovered: Bool

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .background(
                RoundedRectangle(cornerRadius: 6)
                    .fill(Color.accentColor.opacity(configuration.isPressed ? 0.22 : (isHovered ? 0.12 : 0)))
            )
    }
}

/// Transfers of another server than the connected one: asks before switching to it.
private struct ResumeQuestion {
    let site: SiteProfile
    /// Name of the connected site.
    let current: String
    let tasks: [TransferTask]
}
