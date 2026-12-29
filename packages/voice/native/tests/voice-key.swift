// Checks the voice key monitor against real macOS key events, and that a frozen monitor cannot hold back the keyboard.
// It types and freezes a key monitor, so it only runs on a CI machine.
import CoreGraphics
import Foundation

func fail(_ message: String) -> Never { print("FAIL: \(message)"); helper.terminate(); kill(helper.processIdentifier, SIGKILL); exit(1) }

setvbuf(stdout, nil, _IONBF, 0)
let helper = Process()
guard ProcessInfo.processInfo.environment["CI"] == "true", CommandLine.arguments.count == 2 else {
    print("Usage, on a CI machine only: voice-key <felan-voice-helper>"); exit(2)
}
helper.executableURL = URL(fileURLWithPath: CommandLine.arguments[1])
helper.arguments = ["keys"]
let input = Pipe(), output = Pipe()
helper.standardInput = input
helper.standardOutput = output
let lock = NSLock()
var received = ""
output.fileHandleForReading.readabilityHandler = { handle in
    let text = String(decoding: handle.availableData, as: UTF8.self)
    lock.withLock { received += text }
}
func expect(_ text: String) {
    let deadline = Date().addingTimeInterval(10)
    while Date() < deadline {
        if lock.withLock({ if let range = received.range(of: text) { received.removeSubrange(..<range.upperBound); return true }; return false }) { return }
        usleep(10_000)
    }
    fail("no \(text), got \(lock.withLock { received })")
}
func post(_ code: CGKeyCode, down: Bool, flags: UInt64? = nil) {
    guard let event = CGEvent(keyboardEventSource: nil, virtualKey: code, keyDown: down) else { fail("could not create a key event") }
    if let flags { event.type = .flagsChanged; event.flags = CGEventFlags(rawValue: flags) }
    event.post(tap: .cghidEventTap)
}
let rightOption = CGEventFlags.maskAlternate.rawValue | 0x40

try helper.run()
expect("\"listening\"")
input.fileHandleForWriting.write(Data("{\"type\":\"arm\",\"armed\":true}\n".utf8))
usleep(300_000)
post(61, down: true, flags: rightOption)
expect("\"down\"")
post(61, down: false, flags: 0)
expect("\"up\"")
print("The monitor reports the voice key.")

var arrivals = 0
let mask = CGEventMask(1 << CGEventType.keyDown.rawValue)
guard let tap = CGEvent.tapCreate(tap: .cgAnnotatedSessionEventTap, place: .tailAppendEventTap, options: .listenOnly, eventsOfInterest: mask,
    callback: { _, type, event, _ in if type == .keyDown { arrivals += 1 }; return Unmanaged.passUnretained(event) }, userInfo: nil) else { fail("could not observe keys") }
CFRunLoopAddSource(CFRunLoopGetCurrent(), CFMachPortCreateRunLoopSource(nil, tap, 0), .defaultMode)
CGEvent.tapEnable(tap: tap, enable: true)
func delay(_ state: String) -> Double {
    arrivals = 0
    let start = Date()
    post(105, down: true)
    post(105, down: false)
    while arrivals == 0 {
        if Date().timeIntervalSince(start) > 30 { fail("a key press did not arrive in 30 seconds while the monitor was \(state)") }
        CFRunLoopRunInMode(.defaultMode, 0.01, true)
    }
    return Date().timeIntervalSince(start)
}
let normal = delay("running")
print("A key press arrives after \(Int(normal * 1000)) ms.")
kill(helper.processIdentifier, SIGSTOP)
usleep(200_000)
let frozen = delay("frozen")
kill(helper.processIdentifier, SIGCONT)
print("It arrives after \(Int(frozen * 1000)) ms while the monitor is frozen.")
if frozen > 0.5 { fail("a frozen monitor holds back the keyboard") }
input.fileHandleForWriting.write(Data("{\"type\":\"shutdown\"}\n".utf8))
helper.waitUntilExit()
print("PASS")
