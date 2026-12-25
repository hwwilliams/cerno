import AppKit
let a = CommandLine.arguments
if a[1] == "screen" { for s in NSScreen.screens { print("screen", s.frame, "visible", s.visibleFrame, "scale", s.backingScaleFactor) }; exit(0) }
let pid = Int32(a[2])!
if a[1] == "quit" { print("quit sent", NSRunningApplication(processIdentifier: pid)?.terminate() ?? false); exit(0) }
let l = CGWindowListCopyWindowInfo([.optionAll], kCGNullWindowID) as! [[String: Any]]
for w in l where (w[kCGWindowOwnerPID as String] as! Int32) == pid && (w[kCGWindowLayer as String] as! Int) == 0 {
  let b = w[kCGWindowBounds as String] as! [String: Any]; print("   window", b["X"]!, b["Y"]!, b["Width"]!, b["Height"]!, "onscreen", w[kCGWindowIsOnscreen as String] ?? 0) }
