// VeloDrop for macOS — native SwiftUI front-end for the Rust core.
//
// The app itself contains no transfer logic: it makes sure the Rust daemon
// (`velodrop daemon`) is running, shows the peers the daemon discovers via
// mDNS (peers.json), answers incoming-transfer prompts by writing
// decisions/<id>.json, and shells out to `velodrop send` for outgoing
// transfers. All shared state lives in ~/.velodrop (see README).

import SwiftUI
import AppKit
import Combine
import UniformTypeIdentifiers

// MARK: - Models mirroring ~/.velodrop JSON files

struct Peer: Codable, Identifiable {
    var name: String
    var host: String
    var addrs: [String]
    var port: Int
    var os: String
    var version: String
    var lastSeen: Int? = nil
    var id: String { name + ":" + String(port) }
}

struct PendingFile: Codable {
    var relPath: String
    var size: UInt64
    var sha256: String
}

struct PendingRequest: Codable, Identifiable {
    var id: String
    var fromName: String
    var fromAddr: String
    var files: [PendingFile]
    var totalBytes: UInt64
    var receivedAt: Int? = nil
    var textPreview: String? = nil
}

struct ProgressInfo: Codable {
    var transferId: String
    var currentFile: String
    var doneBytes: UInt64
    var totalBytes: UInt64
    var state: String
    var speedBps: UInt64? = nil
}

struct DaemonInfo: Codable {
    var pid: Int
    var port: Int
    var deviceName: String
    var startedAt: Int
}

struct AppConfig: Codable {
    var deviceName: String
    var downloadsDir: String
    var port: Int
    var autoAccept: Bool
    var approvalTimeoutSecs: Int
    var pairingPin: String? = nil
}

struct HistoryEntry: Codable, Identifiable {
    var id: String
    var at: Int
    var direction: String
    var peer: String
    var files: [String]
    var totalBytes: UInt64
    var destDir: String? = nil
    var ok: Bool
    var text: String? = nil
}

// MARK: - App state

@MainActor
final class AppState: ObservableObject {
    @Published var peers: [Peer] = []
    @Published var pending: [PendingRequest] = []
    @Published var progress: ProgressInfo? = nil
    @Published var daemonRunning = false
    @Published var daemonLabel = "데몬 확인 중…"
    @Published var selectedPeerId: String? = nil
    @Published var ipTarget: String = ""
    @Published var sendPin: String = ""
    @Published var pairingPin: String = ""
    @Published var textToSend: String = ""
    @Published var history: [HistoryEntry] = []
    @Published var updateVersion: String? = nil
    @Published var updateURL: String? = nil
    @Published var updateNotice: String? = nil
    @Published var updateChecking: Bool = false
    @Published var installingUpdate: Bool = false
    @Published var stagedFiles: [URL] = []
    @Published var logLines: [String] = []
    @Published var sending = false
    @Published var sendPercent: Double? = nil
    @Published var showSettings = false
    @Published var isDropTargeted = false

    @Published var deviceName: String = ""
    @Published var downloadsDir: String = ""
    @Published var autoAccept: Bool = false

    private let decoder: JSONDecoder = {
        let d = JSONDecoder()
        d.keyDecodingStrategy = .convertFromSnakeCase
        return d
    }()

    var velodropHome: URL {
        if let overridden = ProcessInfo.processInfo.environment["VELODROP_HOME"], !overridden.isEmpty {
            return URL(fileURLWithPath: overridden)
        }
        return FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent(".velodrop")
    }

    /// Locate the Rust binary: bundled in Resources, env override, then PATH-ish spots.
    var velodropBinary: String? {
        if let env = ProcessInfo.processInfo.environment["VELODROP_BIN"], !env.isEmpty {
            return env
        }
        let fm = FileManager.default
        var candidates: [String] = []
        if let res = Bundle.main.resourcePath {
            candidates.append(res + "/velodrop")
        }
        candidates += [
            "/usr/local/bin/velodrop",
            "/opt/homebrew/bin/velodrop",
            fm.homeDirectoryForCurrentUser.path + "/.local/bin/velodrop",
            fm.homeDirectoryForCurrentUser.path + "/.cargo/bin/velodrop",
        ]
        return candidates.first { fm.isExecutableFile(atPath: $0) }
    }

    func log(_ message: String) {
        logLines.append(message)
        if logLines.count > 300 { logLines.removeFirst(logLines.count - 300) }
    }

    private func readJSON<T: Codable>(_ url: URL) -> T? {
        guard let data = try? Data(contentsOf: url) else { return nil }
        return try? decoder.decode(T.self, from: data)
    }

    func refresh() {
        let home = velodropHome
        if let loaded: [Peer] = readJSON(home.appendingPathComponent("peers.json")) {
            peers = loaded
        }
        if let sel = selectedPeerId, !peers.contains(where: { $0.id == sel }) {
            selectedPeerId = peers.first?.id
        } else if selectedPeerId == nil {
            selectedPeerId = peers.first?.id
        }

        let pendingDir = home.appendingPathComponent("pending")
        var found: [PendingRequest] = []
        if let files = try? FileManager.default.contentsOfDirectory(at: pendingDir, includingPropertiesForKeys: nil) {
            for f in files where f.pathExtension == "json" {
                if let req: PendingRequest = readJSON(f) { found.append(req) }
            }
        }
        pending = found.sorted { ($0.receivedAt ?? 0) < ($1.receivedAt ?? 0) }

        // Latest progress file, if any.
        let progressDir = home.appendingPathComponent("progress")
        var latest: ProgressInfo? = nil
        var latestDate = Date.distantPast
        if let files = try? FileManager.default.contentsOfDirectory(at: progressDir, includingPropertiesForKeys: nil) {
            for f in files where f.pathExtension == "json" {
                if let p: ProgressInfo = readJSON(f),
                   let attrs = try? f.resourceValues(forKeys: [.contentModificationDateKey]),
                   let date = attrs.contentModificationDate, date > latestDate {
                    latest = p; latestDate = date
                }
            }
        }
        progress = latest

        if let info: DaemonInfo = readJSON(home.appendingPathComponent("daemon.json")) {
            let alive = kill(pid_t(info.pid), 0) == 0
            daemonRunning = alive
            daemonLabel = alive ? "데몬 실행 중 (pid \(info.pid), 포트 \(info.port))" : "데몬이 실행 중이지 않습니다"
        } else {
            daemonRunning = false
            daemonLabel = "데몬이 실행 중이지 않습니다"
        }

        // While the settings dialog is open, its fields hold in-progress edits;
        // reloading them from disk here would revert typing/folder picks every tick.
        if !showSettings, let cfg: AppConfig = readJSON(home.appendingPathComponent("config.json")) {
            deviceName = cfg.deviceName
            downloadsDir = cfg.downloadsDir
            autoAccept = cfg.autoAccept
            pairingPin = cfg.pairingPin ?? ""
        }
        history = readJSON(home.appendingPathComponent("history.json")) ?? []
    }

    func ensureDaemon() {
        refresh()
        guard !daemonRunning else { return }
        guard let bin = velodropBinary else {
            log("velodrop 바이너리를 찾을 수 없습니다. apps/macos/build.sh로 빌드한 앱을 사용하거나 VELODROP_BIN을 설정하세요.")
            return
        }
        runProcess(bin, ["daemon", "start"], label: "데몬 시작")
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.8) { self.refresh() }
    }

    func stopDaemon() {
        guard let bin = velodropBinary else {
            log("velodrop 바이너리를 찾을 수 없습니다.")
            return
        }
        runProcess(bin, ["daemon", "stop"], label: "데몬 중지")
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.5) { self.refresh() }
    }

    func restartDaemon() {
        guard let bin = velodropBinary else { return }
        DispatchQueue.global(qos: .userInitiated).async {
            for args in [["daemon", "stop"], ["daemon", "start"]] {
                let proc = Process()
                proc.executableURL = URL(fileURLWithPath: bin)
                proc.arguments = args
                do {
                    try proc.run()
                    proc.waitUntilExit()
                } catch {
                    break
                }
            }
            DispatchQueue.main.async { self.refresh() }
        }
    }

    func saveSettings() {
        let url = velodropHome.appendingPathComponent("config.json")
        var cfg: AppConfig = readJSON(url) ?? AppConfig(
            deviceName: deviceName,
            downloadsDir: downloadsDir,
            port: 53317,
            autoAccept: autoAccept,
            approvalTimeoutSecs: 120
        )
        cfg.deviceName = deviceName
        cfg.downloadsDir = downloadsDir
        cfg.autoAccept = autoAccept
        let trimmedPin = pairingPin.trimmingCharacters(in: .whitespacesAndNewlines)
        cfg.pairingPin = trimmedPin.isEmpty ? nil : trimmedPin
        let encoder = JSONEncoder()
        encoder.keyEncodingStrategy = .convertToSnakeCase
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
        if let data = try? encoder.encode(cfg) {
            try? FileManager.default.createDirectory(at: velodropHome, withIntermediateDirectories: true)
            try? data.write(to: url)
            if daemonRunning {
                log("설정을 저장했습니다. 적용을 위해 데몬을 재시작합니다…")
                restartDaemon()
            } else {
                log("설정을 저장했습니다.")
            }
        }
    }

    func decide(_ request: PendingRequest, accept: Bool) {
        let dir = velodropHome.appendingPathComponent("decisions")
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        let url = dir.appendingPathComponent("\(request.id).json")
        let body = "{\"accept\":\(accept)}"
        try? body.write(to: url, atomically: true, encoding: .utf8)
        log("\(accept ? "승인" : "거절")했습니다: \(request.fromName)")
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.5) { self.refresh() }
    }

    func checkForUpdates(manual: Bool = true) {
        guard !updateChecking else { return }
        guard let bin = velodropBinary else {
            if manual {
                updateNotice = "velodrop 바이너리를 찾을 수 없습니다."
            }
            log("velodrop 바이너리를 찾을 수 없습니다.")
            return
        }
        updateChecking = true
        if manual {
            updateNotice = nil
        }
        DispatchQueue.global(qos: .userInitiated).async {
            let proc = Process()
            proc.executableURL = URL(fileURLWithPath: bin)
            proc.arguments = ["update", "--check"]
            let pipe = Pipe()
            proc.standardOutput = pipe
            proc.standardError = pipe
            do {
                try proc.run()
                let data = pipe.fileHandleForReading.readDataToEndOfFile()
                proc.waitUntilExit()
                let text = String(data: data, encoding: .utf8) ?? ""
                DispatchQueue.main.async {
                    self.updateChecking = false
                    var foundNew = false
                    for line in text.split(separator: "\n") {
                        self.log(String(line))
                        if line.contains("새 버전") {
                            foundNew = true
                            for token in line.split(separator: " ") {
                                if token.hasPrefix("http") {
                                    self.updateURL = String(token)
                                } else if token.hasPrefix("v") && token.dropFirst().first?.isNumber == true {
                                    self.updateVersion = String(token)
                                }
                            }
                        }
                    }
                    if manual && !foundNew {
                        let firstLine = text
                            .split(separator: "\n")
                            .map { String($0).trimmingCharacters(in: .whitespacesAndNewlines) }
                            .first(where: { !$0.isEmpty })
                        self.updateNotice = firstLine ?? (proc.terminationStatus == 0 ? "최신 버전입니다." : "업데이트 확인 실패")
                    }
                }
            } catch {
                DispatchQueue.main.async {
                    self.updateChecking = false
                    let msg = "업데이트 확인 실패: \(error.localizedDescription)"
                    if manual { self.updateNotice = msg }
                    self.log(msg)
                }
            }
        }
    }

    func installUpdate() {
        guard !installingUpdate, let bin = velodropBinary else { return }
        installingUpdate = true
        updateNotice = nil
        log("업데이트 설치 중… (앱이 자동으로 교체되고 다시 실행됩니다)")
        let appPid = String(ProcessInfo.processInfo.processIdentifier)
        DispatchQueue.global(qos: .userInitiated).async {
            let proc = Process()
            proc.executableURL = URL(fileURLWithPath: bin)
            proc.arguments = ["update"]
            var env = ProcessInfo.processInfo.environment
            env["VELODROP_APP_PID"] = appPid
            proc.environment = env
            let pipe = Pipe()
            proc.standardOutput = pipe
            proc.standardError = pipe
            do {
                try proc.run()
                let data = pipe.fileHandleForReading.readDataToEndOfFile()
                proc.waitUntilExit()
                let text = String(data: data, encoding: .utf8) ?? ""
                DispatchQueue.main.async {
                    self.installingUpdate = false
                    for line in text.split(separator: "\n") {
                        self.log(String(line))
                    }
                    if proc.terminationStatus == 0 && !text.contains("업데이트 실패") {
                        self.updateVersion = nil
                        self.updateURL = nil
                        if text.contains("앱을 교체하고 다시 실행합니다") {
                            NSApp.terminate(nil)
                        }
                    } else {
                        let errLine = text
                            .split(separator: "\n")
                            .map { String($0) }
                            .first(where: { $0.contains("실패") || $0.contains("error") })
                        self.updateNotice = errLine ?? "업데이트 설치 실패"
                    }
                }
            } catch {
                DispatchQueue.main.async {
                    self.installingUpdate = false
                    let msg = "업데이트 실패: \(error.localizedDescription)"
                    self.updateNotice = msg
                    self.log(msg)
                }
            }
        }
    }

    func sendStaged() {
        guard let peer = peers.first(where: { $0.id == selectedPeerId }) else {
            log("보낼 기기를 선택하세요.")
            return
        }
        sendStagedTo(target: peer.name)
    }

    func sendStagedToIP() {
        let target = ipTarget.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !target.isEmpty else {
            log("IP 주소를 입력하세요.")
            return
        }
        sendStagedTo(target: target)
    }

    func activeTarget() -> String? {
        let ip = ipTarget.trimmingCharacters(in: .whitespacesAndNewlines)
        if !ip.isEmpty { return ip }
        if let selId = selectedPeerId, let peer = peers.first(where: { $0.id == selId }) {
            if let addr = peer.addrs.first {
                return "\(addr):\(peer.port)"
            }
            return peer.name
        }
        return nil
    }

    func pasteClipboard() {
        if let s = NSPasteboard.general.string(forType: .string), !s.isEmpty {
            textToSend = s
        }
    }

    func copyToClipboard(_ text: String) {
        let pb = NSPasteboard.general
        pb.clearContents()
        pb.setString(text, forType: .string)
        log("클립보드에 복사했습니다.")
    }

    func sendTextMessage() {
        let content = textToSend
        guard !content.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty else { return }
        guard let target = activeTarget() else {
            log("보낼 기기를 선택하거나 IP를 입력하세요.")
            return
        }
        guard let bin = velodropBinary else {
            log("velodrop 바이너리를 찾을 수 없습니다.")
            return
        }
        sending = true
        let pin = sendPin.trimmingCharacters(in: .whitespacesAndNewlines)
        log("텍스트 전송 중 → \(target)")
        DispatchQueue.global(qos: .userInitiated).async {
            let proc = Process()
            proc.executableURL = URL(fileURLWithPath: bin)
            var arguments = ["send-text", target]
            if !pin.isEmpty {
                arguments += ["--pin", pin]
            }
            arguments.append(content)
            proc.arguments = arguments
            let pipe = Pipe()
            proc.standardOutput = pipe
            proc.standardError = pipe
            do {
                try proc.run()
                let data = pipe.fileHandleForReading.readDataToEndOfFile()
                proc.waitUntilExit()
                let out = String(data: data, encoding: .utf8)?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
                DispatchQueue.main.async {
                    self.sending = false
                    if proc.terminationStatus == 0 {
                        self.textToSend = ""
                        self.log(out.isEmpty ? "텍스트 전송 완료" : out)
                    } else {
                        self.log(out.isEmpty ? "텍스트 전송 실패 (exit \(proc.terminationStatus))" : out)
                    }
                    self.refresh()
                }
            } catch {
                DispatchQueue.main.async {
                    self.sending = false
                    self.log("텍스트 전송 오류: \(error.localizedDescription)")
                }
            }
        }
    }

    func sendStagedTo(target: String) {
        guard !stagedFiles.isEmpty else {
            log("파일을 먼저 추가하세요 (드래그 앤 드롭).")
            return
        }
        guard let bin = velodropBinary else {
            log("velodrop 바이너리를 찾을 수 없습니다.")
            return
        }
        sending = true
        let pin = sendPin.trimmingCharacters(in: .whitespacesAndNewlines)
        let paths = stagedFiles.map { $0.path }
        log("전송 중 → \(target): \(paths.joined(separator: ", "))")
        DispatchQueue.global(qos: .userInitiated).async {
            let proc = Process()
            proc.executableURL = URL(fileURLWithPath: bin)
            var arguments = ["send", target]
            if !pin.isEmpty {
                arguments += ["--pin", pin]
            }
            arguments += paths
            proc.arguments = arguments
            let pipe = Pipe()
            proc.standardOutput = pipe
            proc.standardError = pipe
            proc.terminationHandler = { _ in
                DispatchQueue.main.async {
                    self.sending = false
                    self.refresh()
                }
            }
            do {
                try proc.run()
                // Stream CLI output live: update the progress bar from its
                // "sending… N%" lines and log the rest as it arrives.
                pipe.fileHandleForReading.readabilityHandler = { handle in
                    let data = handle.availableData
                    guard !data.isEmpty, let text = String(data: data, encoding: .utf8) else { return }
                    DispatchQueue.main.async {
                        for segment in text.split(whereSeparator: { $0 == "\r" || $0 == "\n" }) {
                            let line = segment.trimmingCharacters(in: .whitespaces)
                            guard !line.isEmpty else { continue }
                            if line.contains("sending"), line.contains("%") {
                                let digits = line.split(separator: "%").first.map { $0.filter { $0.isNumber } } ?? ""
                                if let value = Double(digits) {
                                    self.sendPercent = value
                                }
                            } else {
                                self.log(line)
                            }
                        }
                    }
                }
                proc.waitUntilExit()
                pipe.fileHandleForReading.readabilityHandler = nil
                DispatchQueue.main.async {
                    self.sending = false
                    self.sendPercent = nil
                    if proc.terminationStatus == 0 {
                        self.stagedFiles = []
                        self.log("전송 완료")
                    } else {
                        self.log("전송 실패 (exit \(proc.terminationStatus))")
                    }
                    self.refresh()
                }
            } catch {
                DispatchQueue.main.async {
                    self.sending = false
                    self.log("실행 실패: \(error.localizedDescription)")
                }
            }
        }
    }

    private func runProcess(_ bin: String, _ args: [String], label: String) {
        DispatchQueue.global(qos: .userInitiated).async {
            let proc = Process()
            proc.executableURL = URL(fileURLWithPath: bin)
            proc.arguments = args
            do {
                try proc.run()
                proc.waitUntilExit()
                DispatchQueue.main.async { self.log("\(label) 완료 (exit \(proc.terminationStatus))") }
            } catch {
                DispatchQueue.main.async { self.log("\(label) 실패: \(error.localizedDescription)") }
            }
        }
    }

    func pickFiles() {
        let panel = NSOpenPanel()
        panel.canChooseFiles = true
        panel.canChooseDirectories = true
        panel.allowsMultipleSelection = true
        panel.prompt = "추가"
        if panel.runModal() == .OK {
            for url in panel.urls where !stagedFiles.contains(url) {
                stagedFiles.append(url)
            }
        }
    }

    func openDownloadsFolder() {
        let dir = URL(fileURLWithPath: downloadsDir)
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        NSWorkspace.shared.open(dir)
    }

    func openFolder(_ path: String) {
        let dir = URL(fileURLWithPath: path)
        try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        NSWorkspace.shared.open(dir)
    }

    func clearHistory() {
        try? FileManager.default.removeItem(at: velodropHome.appendingPathComponent("history.json"))
        history = []
    }

    func pickDownloadsDir() {
        let panel = NSOpenPanel()
        panel.canChooseFiles = false
        panel.canChooseDirectories = true
        panel.allowsMultipleSelection = false
        panel.prompt = "선택"
        if panel.runModal() == .OK, let url = panel.url {
            downloadsDir = url.path
        }
    }

    func formatBytes(_ n: UInt64) -> String {
        let gb = Double(n) / 1_073_741_824.0
        if gb >= 1 { return String(format: "%.2f GiB", gb) }
        let mb = Double(n) / 1_048_576.0
        if mb >= 1 { return String(format: "%.2f MiB", mb) }
        let kb = Double(n) / 1024.0
        if kb >= 1 { return String(format: "%.0f KiB", kb) }
        return "\(n) B"
    }
}

// MARK: - Views (modern, minimal: header → drop zone → devices → send)

struct ContentView: View {
    @StateObject private var state = AppState()
    private let timer = Timer.publish(every: 2.0, on: .main, in: .common).autoconnect()

    private var selectedPeer: Peer? {
        state.peers.first { $0.id == state.selectedPeerId }
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 20) {
                header
                pendingCards
                updateCard
                dropCard
                textShareCard
                devicesSection
                ipSection
                progressSection
                sendButton
                downloadsCaption
                logSection
                historySection
            }
            .padding(24)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .frame(minWidth: 520, idealWidth: 560, minHeight: 540)
        .background(Color(nsColor: .windowBackgroundColor))
        .sheet(isPresented: $state.showSettings) {
            settingsDialog
        }
        .onAppear {
            state.refresh()
            state.ensureDaemon()
            state.checkForUpdates(manual: false)
        }
        .onReceive(timer) { _ in state.refresh() }
        .onDrop(of: [UTType.fileURL], isTargeted: $state.isDropTargeted) { providers in
            for provider in providers {
                provider.loadObject(ofClass: NSURL.self) { obj, _ in
                    if let nsurl = obj as? NSURL {
                        let url = nsurl as URL
                        DispatchQueue.main.async { state.stagedFiles.append(url) }
                    }
                }
            }
            return true
        }
    }

    // MARK: Header

    private var header: some View {
        HStack(spacing: 12) {
            Group {
                if let icon = NSImage(named: "AppIcon") {
                    Image(nsImage: icon)
                        .resizable()
                        .interpolation(.high)
                } else {
                    ZStack {
                        RoundedRectangle(cornerRadius: 11, style: .continuous)
                            .fill(LinearGradient(
                                colors: [Color.blue, Color.purple],
                                startPoint: .topLeading, endPoint: .bottomTrailing))
                        Image(systemName: "paperplane.fill")
                            .foregroundStyle(.white)
                            .font(.system(size: 16, weight: .semibold))
                    }
                }
            }
            .frame(width: 40, height: 40)

            VStack(alignment: .leading, spacing: 1) {
                HStack(alignment: .firstTextBaseline, spacing: 6) {
                    Text("VeloDrop")
                        .font(.title3.weight(.semibold))
                    if let ver = Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String {
                        Text("v\(ver)")
                            .font(.caption2)
                            .foregroundColor(.secondary)
                    }
                }
                Text("근처 기기와 파일·텍스트 주고받기 · 🔒 E2E 암호화")
                    .font(.caption)
                    .foregroundColor(.secondary)
            }

            Spacer()

            HStack(spacing: 6) {
                Circle()
                    .fill(state.daemonRunning ? Color.green : Color.orange)
                    .frame(width: 7, height: 7)
                Text(state.daemonRunning ? "연결됨" : "중지됨")
                    .font(.caption.weight(.medium))
            }
            .padding(.horizontal, 10)
            .padding(.vertical, 5)
            .background(Capsule().fill(Color(nsColor: .controlBackgroundColor)))
            .overlay(Capsule().stroke(Color.primary.opacity(0.08), lineWidth: 1))

            if state.daemonRunning {
                Button {
                    state.stopDaemon()
                } label: {
                    Label("중지", systemImage: "stop.circle")
                        .font(.caption.weight(.medium))
                }
                .buttonStyle(.bordered)
                .controlSize(.small)
                .help("백그라운드 데몬 중지")
            } else {
                Button {
                    state.ensureDaemon()
                } label: {
                    Label("시작", systemImage: "play.circle")
                        .font(.caption.weight(.medium))
                }
                .buttonStyle(.borderedProminent)
                .controlSize(.small)
                .help("백그라운드 데몬 시작")
            }

            Button {
                state.checkForUpdates(manual: true)
            } label: {
                if state.updateChecking {
                    ProgressView().controlSize(.small)
                } else {
                    Label("업데이트 확인", systemImage: "arrow.down.circle")
                        .font(.caption.weight(.medium))
                }
            }
            .buttonStyle(.bordered)
            .controlSize(.small)
            .disabled(state.updateChecking || state.installingUpdate)
            .help("GitHub 최신 버전 확인")

            Button {
                withAnimation(.easeInOut(duration: 0.2)) { state.showSettings.toggle() }
            } label: {
                Image(systemName: "gearshape")
                    .font(.system(size: 15))
            }
            .buttonStyle(.borderless)
            .foregroundColor(.secondary)
            .help("설정")
        }
    }

    // MARK: Incoming requests

    @ViewBuilder
    private var pendingCards: some View {
        if !state.pending.isEmpty {
            VStack(spacing: 10) {
                ForEach(state.pending) { req in
                    HStack(alignment: .top, spacing: 12) {
                        Image(systemName: "arrow.down.circle.fill")
                            .foregroundColor(.accentColor)
                            .font(.system(size: 22))
                        VStack(alignment: .leading, spacing: 3) {
                            Text("\(req.fromName)님이 전송을 요청했어요")
                                .font(.body.weight(.semibold))
                            if let preview = req.textPreview {
                                Text("💬 \(preview)")
                                    .font(.callout)
                                    .foregroundColor(.secondary)
                                    .lineLimit(3)
                                Text("텍스트 · \(state.formatBytes(req.totalBytes))")
                                    .font(.caption)
                                    .foregroundColor(.secondary)
                            } else {
                                Text(req.files.map { $0.relPath }.joined(separator: ", "))
                                    .font(.callout)
                                    .foregroundColor(.secondary)
                                    .lineLimit(2)
                                Text("\(req.files.count)개 파일 · \(state.formatBytes(req.totalBytes))")
                                    .font(.caption)
                                    .foregroundColor(.secondary)
                            }
                        }
                        Spacer()
                        Button("거절") { state.decide(req, accept: false) }
                            .buttonStyle(.bordered)
                        Button("수신") { state.decide(req, accept: true) }
                            .buttonStyle(.borderedProminent)
                            .keyboardShortcut(.defaultAction)
                    }
                    .padding(14)
                    .background(RoundedRectangle(cornerRadius: 16, style: .continuous)
                        .fill(Color.accentColor.opacity(0.09)))
                }
            }
        }
    }

    // MARK: Update available

    @ViewBuilder
    private var updateCard: some View {
        if let notice = state.updateNotice {
            HStack(spacing: 10) {
                Image(systemName: notice.contains("실패") ? "exclamationmark.triangle.fill" : "checkmark.circle.fill")
                    .foregroundColor(notice.contains("실패") ? .orange : .accentColor)
                Text(notice)
                    .font(.callout)
                Spacer()
                Button("닫기") { state.updateNotice = nil }
                    .buttonStyle(.borderless)
                    .font(.caption.weight(.medium))
            }
            .padding(12)
            .background(RoundedRectangle(cornerRadius: 12, style: .continuous)
                .fill(Color(nsColor: .controlBackgroundColor)))
            .overlay(RoundedRectangle(cornerRadius: 12, style: .continuous)
                .stroke(Color.primary.opacity(0.08), lineWidth: 1))
        }
        if let version = state.updateVersion {
            HStack(alignment: .top, spacing: 12) {
                Image(systemName: "arrow.up.circle.fill")
                    .foregroundColor(.purple)
                    .font(.system(size: 22))
                VStack(alignment: .leading, spacing: 3) {
                    Text("새 버전 \(version) 사용 가능")
                        .font(.body.weight(.semibold))
                    Text(state.installingUpdate ? "업데이트 설치 중… 앱이 곧 다시 실행됩니다" : "지금 업데이트하거나 릴리스 페이지에서 다운로드하세요")
                        .font(.caption)
                        .foregroundColor(.secondary)
                }
                Spacer()
                Button("나중에") { state.updateVersion = nil; state.updateURL = nil }
                    .buttonStyle(.bordered)
                if let urlString = state.updateURL, let url = URL(string: urlString) {
                    Button("릴리스 페이지") { NSWorkspace.shared.open(url) }
                        .buttonStyle(.bordered)
                }
                Button(state.installingUpdate ? "설치 중…" : "지금 업데이트") { state.installUpdate() }
                    .buttonStyle(.borderedProminent)
                    .disabled(state.installingUpdate)
            }
            .padding(14)
            .background(RoundedRectangle(cornerRadius: 16, style: .continuous)
                .fill(Color.purple.opacity(0.10)))
        }
    }

    // MARK: Drop zone + staged files

    private var dropCard: some View {
        VStack(spacing: 12) {
            if state.stagedFiles.isEmpty {
                Image(systemName: "tray.and.arrow.down")
                    .font(.system(size: 30, weight: .light))
                    .foregroundColor(state.isDropTargeted ? .accentColor : .secondary)
                Text("파일을 여기에 놓으세요")
                    .font(.body.weight(.medium))
                Text("드래그 앤 드롭하거나 직접 선택할 수 있어요")
                    .font(.caption)
                    .foregroundColor(.secondary)
                Button("파일 추가") { state.pickFiles() }
                    .buttonStyle(.bordered)
                    .controlSize(.small)
            } else {
                VStack(spacing: 6) {
                    ForEach(state.stagedFiles, id: \.self) { url in
                        HStack(spacing: 8) {
                            Image(systemName: url.hasDirectoryPath ? "folder.fill" : "doc.fill")
                                .foregroundColor(.accentColor)
                            Text(url.lastPathComponent)
                                .lineLimit(1)
                            Spacer()
                            Button {
                                state.stagedFiles.removeAll { $0 == url }
                            } label: {
                                Image(systemName: "xmark.circle.fill")
                                    .foregroundColor(.secondary)
                            }
                            .buttonStyle(.borderless)
                        }
                        .font(.callout)
                    }
                }
                HStack {
                    Spacer()
                    Button("파일 추가") { state.pickFiles() }
                        .buttonStyle(.borderless)
                        .font(.caption.weight(.medium))
                }
            }
        }
        .frame(maxWidth: .infinity, minHeight: 132)
        .padding(18)
        .background(RoundedRectangle(cornerRadius: 18, style: .continuous)
            .fill(Color(nsColor: .controlBackgroundColor)))
        .overlay(
            RoundedRectangle(cornerRadius: 18, style: .continuous)
                .strokeBorder(
                    state.isDropTargeted ? Color.accentColor : Color.primary.opacity(0.10),
                    style: StrokeStyle(lineWidth: state.isDropTargeted ? 2 : 1,
                                       dash: state.stagedFiles.isEmpty ? [6, 5] : []))
        )
        .animation(.easeInOut(duration: 0.15), value: state.isDropTargeted)
    }

    // MARK: Devices

    private var devicesSection: some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 6) {
                Text("근처 기기")
                    .font(.headline)
                if !state.peers.isEmpty {
                    Text("\(state.peers.count)")
                        .font(.caption.weight(.semibold))
                        .foregroundColor(.secondary)
                        .padding(.horizontal, 6)
                        .padding(.vertical, 2)
                        .background(Capsule().fill(Color.primary.opacity(0.08)))
                }
                Spacer()
                if !state.daemonRunning {
                    Button("데몬 시작") { state.ensureDaemon() }
                        .buttonStyle(.borderless)
                        .font(.caption.weight(.medium))
                }
            }

            if state.peers.isEmpty {
                VStack(spacing: 8) {
                    Image(systemName: "wifi.slash")
                        .font(.system(size: 24, weight: .light))
                        .foregroundColor(.secondary)
                    Text("근처에 기기가 없어요")
                        .font(.callout.weight(.medium))
                    Text("같은 네트워크에서 VeloDrop을 실행하면 여기에 나타납니다")
                        .font(.caption)
                        .foregroundColor(.secondary)
                }
                .frame(maxWidth: .infinity)
                .padding(.vertical, 22)
                .background(RoundedRectangle(cornerRadius: 16, style: .continuous)
                    .fill(Color(nsColor: .controlBackgroundColor)))
            } else {
                VStack(spacing: 8) {
                    ForEach(state.peers) { peer in
                        peerRow(peer)
                    }
                }
            }
        }
    }

    private func peerRow(_ peer: Peer) -> some View {
        let selected = peer.id == state.selectedPeerId
        return Button {
            state.selectedPeerId = peer.id
        } label: {
            HStack(spacing: 12) {
                ZStack {
                    RoundedRectangle(cornerRadius: 10, style: .continuous)
                        .fill(Color.accentColor.opacity(selected ? 0.18 : 0.10))
                    Image(systemName: peer.os == "windows" ? "pc" : "laptopcomputer")
                        .foregroundColor(.accentColor)
                        .font(.system(size: 15))
                }
                .frame(width: 38, height: 38)

                VStack(alignment: .leading, spacing: 1) {
                    Text(peer.name)
                        .font(.body.weight(.semibold))
                        .foregroundColor(.primary)
                        .lineLimit(1)
                    Text("\(peer.os) · \(peer.addrs.first ?? peer.host)")
                        .font(.caption)
                        .foregroundColor(.secondary)
                }
                Spacer()
                if selected {
                    Image(systemName: "checkmark.circle.fill")
                        .foregroundColor(.accentColor)
                        .font(.system(size: 18))
                }
            }
            .padding(10)
            .background(RoundedRectangle(cornerRadius: 14, style: .continuous)
                .fill(selected ? Color.accentColor.opacity(0.08)
                               : Color(nsColor: .controlBackgroundColor)))
            .overlay(RoundedRectangle(cornerRadius: 14, style: .continuous)
                .strokeBorder(selected ? Color.accentColor.opacity(0.45) : Color.clear,
                              lineWidth: 1.5))
        }
        .buttonStyle(.plain)
    }

    // MARK: Direct IP input

    private var ipSection: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("IP 직접 입력").font(.headline)
            HStack(spacing: 8) {
                TextField("192.168.0.10 또는 192.168.0.10:53317", text: $state.ipTarget)
                    .textFieldStyle(.roundedBorder)
                TextField("PIN (선택)", text: $state.sendPin)
                    .textFieldStyle(.roundedBorder)
                    .frame(width: 100)
                Button("IP로 전송") { state.sendStagedToIP() }
                    .buttonStyle(.borderedProminent)
                    .disabled(state.sending || state.stagedFiles.isEmpty
                              || state.ipTarget.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
            }
            Text("같은 네트워크의 기기 IP와 포트(기본 53317)를 입력하세요")
                .font(.caption)
                .foregroundColor(.secondary)
        }
    }

    // MARK: Progress + send

    @ViewBuilder
    private var progressSection: some View {
        if state.sending, let pct = state.sendPercent {
            VStack(alignment: .leading, spacing: 6) {
                HStack {
                    Text("전송 중…")
                        .font(.caption)
                        .foregroundColor(.secondary)
                    Spacer()
                    Text("\(Int(pct))%")
                        .font(.caption.weight(.medium))
                        .foregroundColor(.secondary)
                }
                ProgressView(value: pct, total: 100)
                    .controlSize(.small)
            }
        }
        if let p = state.progress, p.totalBytes > 0, p.doneBytes < p.totalBytes,
           p.state == "receiving" || p.state == "sending" {
            VStack(alignment: .leading, spacing: 6) {
                HStack {
                    Text(p.currentFile.isEmpty ? "전송 중…" : p.currentFile)
                        .font(.caption)
                        .foregroundColor(.secondary)
                        .lineLimit(1)
                    Spacer()
                    if let speed = p.speedBps, speed > 0 {
                        Text("\(state.formatBytes(speed))/s")
                            .font(.caption)
                            .foregroundColor(.secondary)
                    }
                    Text("\(Int(Double(p.doneBytes) / Double(p.totalBytes) * 100))%")
                        .font(.caption.weight(.medium))
                        .foregroundColor(.secondary)
                }
                ProgressView(value: Double(p.doneBytes), total: Double(p.totalBytes))
                    .controlSize(.small)
            }
        }
    }

    private var sendButton: some View {
        Button {
            state.sendStaged()
        } label: {
            HStack(spacing: 8) {
                if state.sending {
                    ProgressView().controlSize(.small)
                    Text("전송 중…")
                } else {
                    Image(systemName: "paperplane.fill")
                    Text(sendButtonTitle)
                }
            }
            .font(.body.weight(.semibold))
            .frame(maxWidth: .infinity)
            .padding(.vertical, 4)
        }
        .buttonStyle(.borderedProminent)
        .controlSize(.large)
        .disabled(state.sending || selectedPeer == nil || state.stagedFiles.isEmpty)
    }

    private var sendButtonTitle: String {
        if state.stagedFiles.isEmpty { return "파일을 먼저 놓으세요" }
        if let peer = selectedPeer { return "\(peer.name)에게 보내기" }
        return "기기를 선택하세요"
    }

    // MARK: Settings

    private var settingsDialog: some View {
        VStack(alignment: .leading, spacing: 16) {
            Text("설정")
                .font(.title3.weight(.semibold))

            VStack(alignment: .leading, spacing: 5) {
                Text("기기 이름").font(.caption).foregroundColor(.secondary)
                TextField("예: 내 맥북", text: $state.deviceName)
                    .textFieldStyle(.roundedBorder)
            }

            VStack(alignment: .leading, spacing: 5) {
                Text("다운로드 폴더").font(.caption).foregroundColor(.secondary)
                HStack(spacing: 8) {
                    TextField("", text: $state.downloadsDir)
                        .textFieldStyle(.roundedBorder)
                    Button("선택…") { state.pickDownloadsDir() }
                        .buttonStyle(.bordered)
                }
            }

            VStack(alignment: .leading, spacing: 5) {
                Text("페어링 PIN (선택)").font(.caption).foregroundColor(.secondary)
                TextField("비워 두면 PIN 없이 받습니다", text: $state.pairingPin)
                    .textFieldStyle(.roundedBorder)
                Text("PIN을 설정하면 보내는 쪽이 같은 PIN을 입력해야만 전송됩니다")
                    .font(.caption).foregroundColor(.secondary)
            }

            Toggle("수신 요청 자동 승인 (신뢰하는 네트워크에서만)", isOn: $state.autoAccept)
                .font(.callout)

            HStack(alignment: .bottom) {
                Text("저장하면 데몬이 자동으로 재시작됩니다.")
                    .font(.caption).foregroundColor(.secondary)
                Spacer()
                Button("취소") {
                    state.showSettings = false
                    state.refresh() // restore values from config.json
                }
                .buttonStyle(.bordered)
                .keyboardShortcut(.cancelAction)
                Button("저장") {
                    state.saveSettings()
                    state.showSettings = false
                }
                .buttonStyle(.borderedProminent)
                .keyboardShortcut(.defaultAction)
            }
        }
        .padding(20)
        .frame(width: 440)
    }

    private var downloadsCaption: some View {
        HStack(spacing: 5) {
            Image(systemName: "folder")
            Text("다운로드 폴더: \(state.downloadsDir.isEmpty ? "—" : state.downloadsDir)")
                .lineLimit(1)
                .truncationMode(.middle)
            Spacer()
            Button("폴더 열기") { state.openDownloadsFolder() }
                .buttonStyle(.borderless)
                .font(.caption.weight(.medium))
        }
        .font(.caption)
        .foregroundColor(.secondary)
    }

    private var textShareCard: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text("💬 텍스트 / 클립보드 빠른 전송")
                .font(.subheadline.weight(.semibold))
            HStack(spacing: 8) {
                TextField("보낼 텍스트나 링크를 입력하세요", text: $state.textToSend)
                    .textFieldStyle(.roundedBorder)
                Button("붙여넣기") { state.pasteClipboard() }
                    .buttonStyle(.bordered)
                Button("텍스트 전송") { state.sendTextMessage() }
                    .buttonStyle(.borderedProminent)
                    .disabled(state.sending
                              || state.textToSend.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
                              || state.activeTarget() == nil)
            }
        }
        .padding(14)
        .background(RoundedRectangle(cornerRadius: 16, style: .continuous)
            .fill(Color(nsColor: .controlBackgroundColor)))
        .overlay(RoundedRectangle(cornerRadius: 16, style: .continuous)
            .stroke(Color.primary.opacity(0.08), lineWidth: 1))
    }

    private var historySection: some View {
        DisclosureGroup("전송 기록") {
            if state.history.isEmpty {
                Text("아직 기록이 없어요").font(.caption).foregroundColor(.secondary)
            } else {
                VStack(alignment: .leading, spacing: 8) {
                    HStack {
                        Spacer()
                        Button("전체 지우기") { state.clearHistory() }
                            .buttonStyle(.borderless)
                            .font(.caption.weight(.medium))
                    }
                    ForEach(Array(state.history.reversed().prefix(30))) { entry in
                        HStack(alignment: .top, spacing: 8) {
                            Image(systemName: entry.direction == "receive" ? "arrow.down.circle" : "arrow.up.circle")
                                .foregroundColor(entry.direction == "receive" ? .accentColor : .purple)
                            VStack(alignment: .leading, spacing: 2) {
                                if let text = entry.text {
                                    Text(entry.peer + " · 💬 " + String(text.trimmingCharacters(in: .whitespacesAndNewlines).prefix(60)))
                                        .font(.callout)
                                        .lineLimit(1)
                                } else {
                                    Text(entry.peer + " · " + entry.files.joined(separator: ", "))
                                        .font(.callout)
                                        .lineLimit(1)
                                }
                                Text(formatDate(entry.at) + " · " + entry.direction + " · " + state.formatBytes(entry.totalBytes))
                                    .font(.caption)
                                    .foregroundColor(.secondary)
                            }
                            Spacer()
                            if entry.ok {
                                if let text = entry.text {
                                    Button("복사") { state.copyToClipboard(text) }
                                        .buttonStyle(.borderless)
                                        .font(.caption.weight(.medium))
                                } else if let dest = entry.destDir {
                                    Button("폴더 열기") { state.openFolder(dest) }
                                        .buttonStyle(.borderless)
                                        .font(.caption.weight(.medium))
                                }
                            }
                        }
                    }
                }
            }
        }
        .font(.caption.weight(.medium))
        .foregroundColor(.secondary)
    }

    private func formatDate(_ unix: Int) -> String {
        let formatter = DateFormatter()
        formatter.dateFormat = "yyyy-MM-dd HH:mm"
        return formatter.string(from: Date(timeIntervalSince1970: TimeInterval(unix)))
    }

    // MARK: Log

    private var logSection: some View {
        DisclosureGroup("활동 로그") {
            ScrollView {
                VStack(alignment: .leading, spacing: 3) {
                    if state.logLines.isEmpty {
                        Text("아직 활동이 없어요").font(.caption).foregroundColor(.secondary)
                    }
                    ForEach(Array(state.logLines.enumerated()), id: \.offset) { _, line in
                        Text(line)
                            .font(.system(.caption, design: .monospaced))
                            .foregroundColor(.secondary)
                            .textSelection(.enabled)
                            .frame(maxWidth: .infinity, alignment: .leading)
                    }
                }
                .padding(10)
            }
            .frame(height: 110)
            .background(RoundedRectangle(cornerRadius: 12, style: .continuous)
                .fill(Color(nsColor: .controlBackgroundColor)))
        }
        .font(.caption.weight(.medium))
        .foregroundColor(.secondary)
    }
}

@main
struct VeloDropApp: App {
    var body: some Scene {
        WindowGroup("VeloDrop") {
            ContentView()
        }
        .windowResizability(.contentMinSize)
        .defaultSize(width: 560, height: 640)
    }
}
