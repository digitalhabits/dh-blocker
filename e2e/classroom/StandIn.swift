// A small window that says whether it can be seen. See app-matrix.mjs.
//   standin <state file> [menubar]    standin --list
import AppKit

let args = CommandLine.arguments
if args.contains("--list") {
    for app in NSWorkspace.shared.runningApplications where app.activationPolicy == .regular {
        print(app.localizedName ?? "", app.executableURL?.lastPathComponent ?? "", separator: "\t")
    }
    exit(0)
}
let state = URL(fileURLWithPath: args[1])
let app = NSApplication.shared
app.setActivationPolicy(args.contains("menubar") ? .accessory : .regular)
let place = CGFloat(abs(args[1].hashValue) % 300)
let window = NSWindow(contentRect: NSRect(x: 40 + place, y: 40 + place / 2, width: 320, height: 200),
                      styleMask: [.titled, .closable, .miniaturizable], backing: .buffered, defer: false)
window.title = ProcessInfo.processInfo.processName
window.orderFrontRegardless()
// Without this macOS slows the timer of an app nobody looks at.
let awake = ProcessInfo.processInfo.beginActivity(options: .userInitiated, reason: "test")
Timer.scheduledTimer(withTimeInterval: 0.2, repeats: true) { _ in
    let ask = state.appendingPathExtension("show")
    if FileManager.default.fileExists(atPath: ask.path) {
        try? FileManager.default.removeItem(at: ask)
        app.unhideWithoutActivation()
        window.orderFrontRegardless()
    }
    let seen = !app.isHidden && window.isVisible && !window.isMiniaturized
    try? (seen ? "open" : "away").write(to: state, atomically: true, encoding: .utf8)
}
app.run()
