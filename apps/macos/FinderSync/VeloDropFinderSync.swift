// VeloDrop Finder Sync extension.
//
// Adds a "VeloDrop" submenu to Finder's right-click menu:
//   VeloDrop > 보내기: <peer>   (peers come from ~/.velodrop/peers.json,
//                                refreshed continuously by the Rust daemon)
//   VeloDrop > VeloDrop 열기     (opens the host GUI app)
//
// The extension contains no transfer logic of its own: it shells out to the
// bundled `velodrop` binary (`velodrop send <peer> <files...>`), exactly like
// the GUI does. Build this with Xcode (see ../project.yml and ../README.md);
// it cannot be built with plain swiftc because appex bundles must be signed
// and embedded by Xcode.

import FinderSync
import AppKit

private struct Peer: Codable {
    var name: String
    var host: String
    var addrs: [String]
    var port: Int
    var os: String
    var version: String
}

final class FinderSyncExtension: FIFinderSync {
    override init() {
        super.init()
        // Offer the menu everywhere in Finder.
        FIFinderSyncController.default().directoryURLs = [URL(fileURLWithPath: "/")]
    }

    override func menu(for menuKind: FIMenuKind) -> NSMenu {
        let menu = NSMenu(title: "")
        let sendItem = NSMenuItem(title: "VeloDrop으로 전송", action: nil, keyEquivalent: "")
        let submenu = NSMenu(title: "VeloDrop으로 전송")

        let peers = loadPeers()
        if peers.isEmpty {
            let empty = NSMenuItem(title: "근처 기기 없음 (VeloDrop 실행 필요)", action: nil, keyEquivalent: "")
            empty.isEnabled = false
            submenu.addItem(empty)
        } else {
            for peer in peers {
                let item = NSMenuItem(
                    title: "\(peer.name) (\(peer.os))",
                    action: #selector(sendToPeer(_:)),
                    keyEquivalent: ""
                )
                item.target = self
                item.representedObject = peer.name
                submenu.addItem(item)
            }
        }
        sendItem.submenu = submenu
        menu.addItem(sendItem)

        let openItem = NSMenuItem(title: "VeloDrop 열기", action: #selector(openApp(_:)), keyEquivalent: "")
        openItem.target = self
        menu.addItem(openItem)
        return menu
    }

    @objc func sendToPeer(_ sender: NSMenuItem) {
        guard let peerName = sender.representedObject as? String else { return }
        let urls = FIFinderSyncController.default().selectedItemURLs() ?? []
        guard !urls.isEmpty else { return }
        guard let binary = velodropBinary() else {
            showAlert(title: "VeloDrop", message: "velodrop 바이너리를 찾을 수 없습니다.")
            return
        }
        let paths = urls.map { $0.path }
        DispatchQueue.global(qos: .userInitiated).async {
            let proc = Process()
            proc.executableURL = URL(fileURLWithPath: binary)
            proc.arguments = ["send", peerName] + paths
            let pipe = Pipe()
            proc.standardOutput = pipe
            proc.standardError = pipe
            do {
                try proc.run()
                let data = pipe.fileHandleForReading.readDataToEndOfFile()
                proc.waitUntilExit()
                let text = String(data: data, encoding: .utf8) ?? ""
                DispatchQueue.main.async {
                    if proc.terminationStatus == 0 {
                        self.showAlert(title: "VeloDrop", message: "\(peerName)에게 전송을 완료했습니다.")
                    } else {
                        self.showAlert(title: "VeloDrop 전송 실패", message: text.isEmpty ? "exit \(proc.terminationStatus)" : text)
                    }
                }
            } catch {
                DispatchQueue.main.async {
                    self.showAlert(title: "VeloDrop", message: "실행 실패: \(error.localizedDescription)")
                }
            }
        }
    }

    @objc func openApp(_ sender: NSMenuItem) {
        // The appex lives at VeloDrop.app/Contents/PlugIns/VeloDropFinderSync.appex
        let appURL = Bundle.main.bundleURL
            .deletingLastPathComponent() // PlugIns
            .deletingLastPathComponent() // Contents
        NSWorkspace.shared.openApplication(at: appURL, configuration: NSWorkspace.OpenConfiguration()) { _, _ in }
    }

    private func loadPeers() -> [Peer] {
        let home: URL
        if let overridden = ProcessInfo.processInfo.environment["VELODROP_HOME"], !overridden.isEmpty {
            home = URL(fileURLWithPath: overridden)
        } else {
            home = FileManager.default.homeDirectoryForCurrentUser.appendingPathComponent(".velodrop")
        }
        let url = home.appendingPathComponent("peers.json")
        guard let data = try? Data(contentsOf: url) else { return [] }
        let decoder = JSONDecoder()
        decoder.keyDecodingStrategy = .convertFromSnakeCase
        return (try? decoder.decode([Peer].self, from: data)) ?? []
    }

    private func velodropBinary() -> String? {
        let fm = FileManager.default
        var candidates: [String] = []
        // Bundled copy: <App>.app/Contents/Resources/velodrop
        candidates.append(
            Bundle.main.bundleURL
                .deletingLastPathComponent()
                .deletingLastPathComponent()
                .appendingPathComponent("Resources/velodrop").path
        )
        candidates += [
            "/usr/local/bin/velodrop",
            "/opt/homebrew/bin/velodrop",
            fm.homeDirectoryForCurrentUser.path + "/.local/bin/velodrop",
        ]
        return candidates.first { fm.isExecutableFile(atPath: $0) }
    }

    private func showAlert(title: String, message: String) {
        let alert = NSAlert()
        alert.messageText = title
        alert.informativeText = message
        alert.alertStyle = .informational
        alert.runModal()
    }
}
