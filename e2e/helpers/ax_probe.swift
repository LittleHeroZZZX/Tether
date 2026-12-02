import ApplicationServices
import AppKit
import Foundation

struct AXBox: Hashable {
    let element: AXUIElement

    static func == (lhs: AXBox, rhs: AXBox) -> Bool {
        CFEqual(lhs.element, rhs.element)
    }

    func hash(into hasher: inout Hasher) {
        hasher.combine(CFHash(element))
    }
}

struct RectInfo {
    let x: Double
    let y: Double
    let width: Double
    let height: Double

    var minX: Double { x }
    var maxX: Double { x + width }
    var minY: Double { y }
    var maxY: Double { y + height }

    var jsonObject: [String: Any] {
        [
            "x": x,
            "y": y,
            "width": width,
            "height": height,
        ]
    }
}

struct TargetOptions {
    var pid: pid_t?
    var bundleId: String = "com.tether.app"
    var appName: String?
    var hasExplicitBundleOrName: Bool = false
}

struct MatchCriteria {
    var exactId: String?
    var idContains: String?
    var matchSubstrings: [String] = []
    var role: String?
    var windowTitle: String?
    var windowId: String?
    var timeout: Double = 0.0
}

func isActivationSuppressed() -> Bool {
    let raw = (ProcessInfo.processInfo.environment["TETHER_TEST_NO_ACTIVATE"] ?? "")
        .trimmingCharacters(in: .whitespacesAndNewlines)
        .lowercased()
    return raw == "1" || raw == "true" || raw == "yes"
}

func writeStderr(_ message: String) {
    if let data = (message + "\n").data(using: .utf8) {
        FileHandle.standardError.write(data)
    }
}

func printJSON(_ value: Any) {
    do {
        let data = try JSONSerialization.data(withJSONObject: value, options: [.sortedKeys])
        if let str = String(data: data, encoding: .utf8) {
            print(str)
        }
    } catch {
        writeStderr("JSON serialization error: \(error)")
    }
}

func axCopyAttribute(_ element: AXUIElement, _ attr: String) -> AnyObject? {
    var value: CFTypeRef?
    let err = AXUIElementCopyAttributeValue(element, attr as CFString, &value)
    guard err == .success, let v = value else {
        return nil
    }
    return v
}

func axString(_ element: AXUIElement, _ attr: String) -> String? {
    guard let v = axCopyAttribute(element, attr) else {
        return nil
    }
    if let s = v as? String {
        return s
    }
    if let n = v as? NSNumber {
        return n.stringValue
    }
    if let attrStr = v as? NSAttributedString {
        return attrStr.string
    }
    return nil
}

func axBool(_ element: AXUIElement, _ attr: String) -> Bool? {
    guard let v = axCopyAttribute(element, attr) else {
        return nil
    }
    if let b = v as? Bool {
        return b
    }
    if let n = v as? NSNumber {
        return n.boolValue
    }
    return nil
}

func axElement(_ element: AXUIElement, _ attr: String) -> AXUIElement? {
    guard let v = axCopyAttribute(element, attr) else {
        return nil
    }
    let cfVal: CFTypeRef = v
    guard CFGetTypeID(cfVal) == AXUIElementGetTypeID() else {
        return nil
    }
    return (cfVal as! AXUIElement)
}

func axElementArray(_ element: AXUIElement, _ attr: String) -> [AXUIElement] {
    guard let v = axCopyAttribute(element, attr), let arr = v as? [AnyObject] else {
        return []
    }
    var result: [AXUIElement] = []
    result.reserveCapacity(arr.count)
    for item in arr {
        let cfItem: CFTypeRef = item
        if CFGetTypeID(cfItem) == AXUIElementGetTypeID() {
            result.append(cfItem as! AXUIElement)
        }
    }
    return result
}

func axChildren(_ element: AXUIElement) -> [AXUIElement] {
    return axElementArray(element, kAXChildrenAttribute as String)
}

func axFrame(_ element: AXUIElement) -> RectInfo? {
    if let v = axCopyAttribute(element, "AXFrame") {
        let cfVal: CFTypeRef = v
        if CFGetTypeID(cfVal) == AXValueGetTypeID() {
            let axVal = cfVal as! AXValue
            var rect = CGRect.zero
            if AXValueGetValue(axVal, .cgRect, &rect) {
                if rect.origin.x.isFinite && rect.origin.y.isFinite && rect.size.width.isFinite && rect.size.height.isFinite {
                    return RectInfo(
                        x: Double(rect.origin.x),
                        y: Double(rect.origin.y),
                        width: Double(rect.size.width),
                        height: Double(rect.size.height)
                    )
                }
            }
        }
    }

    var pt = CGPoint.zero
    var sz = CGSize.zero
    var hasPt = false
    var hasSz = false

    if let vp = axCopyAttribute(element, kAXPositionAttribute as String) {
        let cfVal: CFTypeRef = vp
        if CFGetTypeID(cfVal) == AXValueGetTypeID() {
            let axVal = cfVal as! AXValue
            hasPt = AXValueGetValue(axVal, .cgPoint, &pt)
        }
    }
    if let vs = axCopyAttribute(element, kAXSizeAttribute as String) {
        let cfVal: CFTypeRef = vs
        if CFGetTypeID(cfVal) == AXValueGetTypeID() {
            let axVal = cfVal as! AXValue
            hasSz = AXValueGetValue(axVal, .cgSize, &sz)
        }
    }

    if hasPt && hasSz && pt.x.isFinite && pt.y.isFinite && sz.width.isFinite && sz.height.isFinite {
        return RectInfo(
            x: Double(pt.x),
            y: Double(pt.y),
            width: Double(sz.width),
            height: Double(sz.height)
        )
    }
    return nil
}

func axActions(_ element: AXUIElement) -> [String] {
    var names: CFArray?
    let err = AXUIElementCopyActionNames(element, &names)
    guard err == .success, let arr = names as? [String] else {
        return []
    }
    return arr
}

func scrollElementToVisible(_ element: AXUIElement) -> Bool {
    var current: AXUIElement? = element
    for _ in 0..<6 {
        guard let node = current else { break }
        if axActions(node).contains("AXScrollToVisible") {
            if AXUIElementPerformAction(node, "AXScrollToVisible" as CFString) == .success {
                return true
            }
        }
        current = axElement(node, kAXParentAttribute as String)
    }
    return false
}

func elementSummary(_ element: AXUIElement) -> [String: Any] {
    let idVal = axString(element, kAXIdentifierAttribute as String)
    let roleVal = axString(element, kAXRoleAttribute as String)
    let subroleVal = axString(element, kAXSubroleAttribute as String)
    let titleVal = axString(element, kAXTitleAttribute as String)
    let descVal = axString(element, kAXDescriptionAttribute as String)
    let valueVal = axString(element, kAXValueAttribute as String)
    let enabledVal = axBool(element, kAXEnabledAttribute as String)
    let frameVal = axFrame(element)
    let childrenCount = axChildren(element).count

    return [
        "id": idVal ?? NSNull(),
        "role": roleVal ?? NSNull(),
        "subrole": subroleVal ?? NSNull(),
        "title": titleVal ?? NSNull(),
        "description": descVal ?? NSNull(),
        "value": valueVal ?? NSNull(),
        "enabled": enabledVal ?? true,
        "frame": frameVal?.jsonObject ?? NSNull(),
        "children_count": childrenCount,
    ]
}

func resolveApplication(_ target: TargetOptions) -> (pid: pid_t, appName: String?, runningApp: NSRunningApplication?)? {
    if let pid = target.pid {
        guard pid > 0 else {
            return nil
        }
        if let running = NSRunningApplication(processIdentifier: pid) {
            if running.isTerminated {
                return nil
            }
            return (pid, running.localizedName ?? target.appName, running)
        }
        if kill(pid, 0) == 0 || errno == EPERM {
            return (pid, target.appName, nil)
        }
        return nil
    }

    if let name = target.appName {
        let matches = NSWorkspace.shared.runningApplications.filter {
            ($0.localizedName ?? "").caseInsensitiveCompare(name) == .orderedSame
        }
        if let first = matches.first {
            return (first.processIdentifier, first.localizedName, first)
        }
        return nil
    }

    let matches = NSRunningApplication.runningApplications(withBundleIdentifier: target.bundleId)
    if let first = matches.first {
        return (first.processIdentifier, first.localizedName, first)
    }
    return nil
}

func collectExtrasMenuBar(_ appElement: AXUIElement) -> AXUIElement? {
    if let mb = axElement(appElement, "AXExtrasMenuBar") {
        return mb
    }
    if let mb = axElement(appElement, "AXExtraMenuBar") {
        return mb
    }
    return nil
}

func collectPopoverRoots(_ appElement: AXUIElement) -> [AXUIElement] {
    var roots: [AXUIElement] = []
    var seen = Set<AXBox>()

    func appendUnique(_ el: AXUIElement) {
        let box = AXBox(element: el)
        if seen.insert(box).inserted {
            roots.append(el)
        }
    }

    let popoverRoles: Set<String> = ["AXPopover", "AXSheet", "AXMenu", "AXWindow"]

    if let extrasBar = collectExtrasMenuBar(appElement) {
        for item in axChildren(extrasBar) {
            for child in axChildren(item) {
                let role = axString(child, kAXRoleAttribute as String) ?? ""
                if popoverRoles.contains(role) || axFrame(child) != nil {
                    appendUnique(child)
                }
            }
        }
    }

    for child in axChildren(appElement) {
        let role = axString(child, kAXRoleAttribute as String) ?? ""
        if role == "AXPopover" || role == "AXSheet" || role == "AXMenu" {
            appendUnique(child)
        }
    }

    return roots
}

func collectSearchRoots(_ appElement: AXUIElement, windowTitle: String? = nil, windowId: String? = nil) -> [AXUIElement] {
    var roots: [AXUIElement] = []
    var seen = Set<AXBox>()

    func matchesWindowFilter(_ win: AXUIElement) -> Bool {
        if let wt = windowTitle, !wt.isEmpty {
            let title = axString(win, kAXTitleAttribute as String) ?? ""
            if !title.localizedCaseInsensitiveContains(wt) {
                return false
            }
        }
        if let wid = windowId, !wid.isEmpty {
            let ident = axString(win, kAXIdentifierAttribute as String) ?? ""
            if ident != wid {
                return false
            }
        }
        return true
    }

    func appendUnique(_ el: AXUIElement) {
        if !matchesWindowFilter(el) {
            return
        }
        let box = AXBox(element: el)
        if seen.insert(box).inserted {
            roots.append(el)
        }
    }

    for pop in collectPopoverRoots(appElement) {
        appendUnique(pop)
    }
    if let focused = axElement(appElement, kAXFocusedWindowAttribute as String) {
        appendUnique(focused)
    }
    for win in axElementArray(appElement, kAXWindowsAttribute as String) {
        appendUnique(win)
    }
    if let mainWin = axElement(appElement, kAXMainWindowAttribute as String) {
        appendUnique(mainWin)
    }

    return roots
}

func windowDict(_ win: AXUIElement, index: Int, mainWin: AXUIElement?, focusedWin: AXUIElement?) -> [String: Any] {
    let isMain = mainWin.map { CFEqual($0, win) } ?? false
    let isFocused = focusedWin.map { CFEqual($0, win) } ?? false
    let isMin = axBool(win, kAXMinimizedAttribute as String) ?? false
    return [
        "index": index,
        "id": axString(win, kAXIdentifierAttribute as String) ?? NSNull(),
        "title": axString(win, kAXTitleAttribute as String) ?? "",
        "role": axString(win, kAXRoleAttribute as String) ?? "AXWindow",
        "subrole": axString(win, kAXSubroleAttribute as String) ?? NSNull(),
        "main": isMain,
        "focused": isFocused,
        "minimized": isMin,
        "frame": axFrame(win)?.jsonObject ?? NSNull(),
    ]
}

func descendantTextSummary(_ element: AXUIElement, maxDepth: Int = 6) -> String {
    var parts: [String] = []
    var visited = Set<AXBox>()

    func walk(_ node: AXUIElement, depth: Int) {
        if depth > maxDepth {
            return
        }
        let box = AXBox(element: node)
        guard visited.insert(box).inserted else {
            return
        }
        let role = axString(node, kAXRoleAttribute as String) ?? ""
        if role == "AXStaticText" || role == "AXButton" || role == "AXMenuBarItem" {
            for attr in [
                kAXTitleAttribute as String,
                kAXValueAttribute as String,
                kAXDescriptionAttribute as String,
            ] {
                if let s = axString(node, attr)?.trimmingCharacters(in: .whitespacesAndNewlines), !s.isEmpty {
                    if !parts.contains(s) {
                        parts.append(s)
                    }
                }
            }
        }
        for child in axChildren(node) {
            walk(child, depth: depth + 1)
        }
    }

    walk(element, depth: 0)
    return parts.joined(separator: " ")
}

func elementCandidateStrings(_ element: AXUIElement) -> [String] {
    var candidates: [String] = []
    for attr in [
        kAXIdentifierAttribute as String,
        kAXTitleAttribute as String,
        kAXDescriptionAttribute as String,
        kAXValueAttribute as String,
        kAXHelpAttribute as String,
        "AXPlaceholderValue",
    ] {
        if let s = axString(element, attr), !s.isEmpty {
            candidates.append(s)
        }
    }
    for child in axChildren(element) {
        let childRole = axString(child, kAXRoleAttribute as String) ?? ""
        if childRole == "AXStaticText" {
            if let v = axString(child, kAXValueAttribute as String), !v.isEmpty {
                candidates.append(v)
            }
            if let t = axString(child, kAXTitleAttribute as String), !t.isEmpty {
                candidates.append(t)
            }
        }
    }
    return candidates
}

func matchesCriteria(_ element: AXUIElement, _ criteria: MatchCriteria) -> Bool {
    if let role = criteria.role, !role.isEmpty {
        let elRole = axString(element, kAXRoleAttribute as String) ?? ""
        if elRole != role {
            return false
        }
    }

    if let exactId = criteria.exactId, !exactId.isEmpty {
        let elId = axString(element, kAXIdentifierAttribute as String) ?? ""
        if elId != exactId {
            return false
        }
    }

    if let idContains = criteria.idContains, !idContains.isEmpty {
        let elId = axString(element, kAXIdentifierAttribute as String) ?? ""
        if !elId.localizedCaseInsensitiveContains(idContains) {
            return false
        }
    }

    if !criteria.matchSubstrings.isEmpty {
        let candidates = elementCandidateStrings(element)
        let matched = criteria.matchSubstrings.contains { needle in
            candidates.contains { cand in
                cand.localizedCaseInsensitiveContains(needle)
            }
        }
        if !matched {
            return false
        }
    }

    return true
}

struct SearchMatch {
    let element: AXUIElement
    let inModalOverlay: Bool
}

func searchMatches(roots: [AXUIElement], criteria: MatchCriteria, maxDepth: Int = 32) -> [SearchMatch] {
    var results: [SearchMatch] = []
    var visited = Set<AXBox>()

    func walk(_ node: AXUIElement, depth: Int, inModalOverlay: Bool) {
        if depth > maxDepth {
            return
        }
        let box = AXBox(element: node)
        guard visited.insert(box).inserted else {
            return
        }
        let nodeRole = axString(node, kAXRoleAttribute as String) ?? ""
        let nowInModal = inModalOverlay || nodeRole == "AXSheet" || nodeRole == "AXPopover" || nodeRole == "AXMenu"
        if matchesCriteria(node, criteria) {
            results.append(SearchMatch(element: node, inModalOverlay: nowInModal))
        }
        for child in axChildren(node) {
            let childRole = axString(child, kAXRoleAttribute as String) ?? ""
            if childRole == "AXSheet" || childRole == "AXPopover" {
                walk(child, depth: depth + 1, inModalOverlay: true)
            }
        }
        for child in axChildren(node) {
            let childRole = axString(child, kAXRoleAttribute as String) ?? ""
            if childRole != "AXSheet" && childRole != "AXPopover" {
                walk(child, depth: depth + 1, inModalOverlay: nowInModal)
            }
        }
    }

    for root in roots {
        let rootRole = axString(root, kAXRoleAttribute as String) ?? ""
        let rootSubrole = axString(root, kAXSubroleAttribute as String) ?? ""
        let startInModal = (
            rootRole == "AXSheet"
            || rootRole == "AXPopover"
            || rootRole == "AXMenu"
            || rootSubrole == "AXFloatingWindow"
            || rootSubrole == "AXSystemFloatingWindow"
            || rootSubrole == "AXDialog"
        )
        walk(root, depth: 0, inModalOverlay: startInModal)
    }
    return results
}

func searchElements(roots: [AXUIElement], criteria: MatchCriteria, maxDepth: Int = 32) -> [AXUIElement] {
    searchMatches(roots: roots, criteria: criteria, maxDepth: maxDepth).map(\.element)
}

func matchNeedleRank(_ el: AXUIElement, criteria: MatchCriteria) -> (needleIdx: Int, exactMatch: Int) {
    let cands = elementCandidateStrings(el)
    var bestNeedleIdx = Int.max
    var exactMatch = 1
    for (idx, needle) in criteria.matchSubstrings.enumerated() {
        if cands.contains(where: { $0.localizedCaseInsensitiveCompare(needle) == .orderedSame }) {
            bestNeedleIdx = min(bestNeedleIdx, idx)
            exactMatch = 0
            break
        }
        if cands.contains(where: { $0.localizedCaseInsensitiveContains(needle) }) {
            bestNeedleIdx = min(bestNeedleIdx, idx)
        }
    }
    return (bestNeedleIdx, exactMatch)
}

func rankClickMatches(_ matches: [SearchMatch], criteria: MatchCriteria) -> [AXUIElement] {
    let preferredRoles: Set<String> = [
        "AXButton", "AXRadioButton", "AXPopUpButton", "AXCheckBox",
        "AXMenuItem", "AXMenuBarItem", "AXLink", "AXSegmentedControl", "AXDisclosureTriangle",
    ]
    let secondaryRoles: Set<String> = ["AXRow", "AXCell"]

    func score(_ m: SearchMatch, index: Int) -> (Int, Int, Int, Int, Double, Int) {
        let el = m.element
        let modalTier = m.inModalOverlay ? 0 : 1
        let role = axString(el, kAXRoleAttribute as String) ?? ""
        let actions = Set(axActions(el))
        let hasPressAction = actions.contains(kAXPressAction as String)
            || actions.contains(kAXConfirmAction as String)
            || actions.contains(kAXPickAction as String)

        let roleTier: Int
        if preferredRoles.contains(role) {
            roleTier = 0
        } else if hasPressAction && role != "AXGroup" {
            roleTier = 1
        } else if secondaryRoles.contains(role) || hasPressAction {
            roleTier = 2
        } else {
            roleTier = 3
        }

        let needle = matchNeedleRank(el, criteria: criteria)
        let area = (roleTier == 3)
            ? (axFrame(el).map { max(0.0, $0.width) * max(0.0, $0.height) } ?? Double.greatestFiniteMagnitude)
            : 0.0
        return (modalTier, roleTier, needle.needleIdx, needle.exactMatch, area, index)
    }

    return matches.enumerated()
        .sorted { lhs, rhs in
            let l = score(lhs.element, index: lhs.offset)
            let r = score(rhs.element, index: rhs.offset)
            if l.0 != r.0 { return l.0 < r.0 }
            if l.1 != r.1 { return l.1 < r.1 }
            if l.2 != r.2 { return l.2 < r.2 }
            if l.3 != r.3 { return l.3 < r.3 }
            if l.4 != r.4 { return l.4 < r.4 }
            return l.5 < r.5
        }
        .map(\.element.element)
}

func rankTextMatches(_ matches: [SearchMatch], criteria: MatchCriteria) -> [AXUIElement] {
    let textRoles: Set<String> = ["AXTextField", "AXTextArea", "AXSearchField", "AXComboBox"]
    func score(_ m: SearchMatch, index: Int) -> (Int, Int, Int, Int, Int) {
        let el = m.element
        let modalTier = m.inModalOverlay ? 0 : 1
        let role = axString(el, kAXRoleAttribute as String) ?? ""
        var settable: DarwinBoolean = false
        let err = AXUIElementIsAttributeSettable(el, kAXValueAttribute as CFString, &settable)
        let isSettable = (err == .success && settable.boolValue)
        let tier: Int
        if textRoles.contains(role) && isSettable {
            tier = 0
        } else if textRoles.contains(role) {
            tier = 1
        } else if isSettable {
            tier = 2
        } else {
            tier = 3
        }
        let needle = matchNeedleRank(el, criteria: criteria)
        return (modalTier, tier, needle.needleIdx, needle.exactMatch, index)
    }
    return matches.enumerated()
        .sorted { lhs, rhs in
            let l = score(lhs.element, index: lhs.offset)
            let r = score(rhs.element, index: rhs.offset)
            if l.0 != r.0 { return l.0 < r.0 }
            if l.1 != r.1 { return l.1 < r.1 }
            if l.2 != r.2 { return l.2 < r.2 }
            if l.3 != r.3 { return l.3 < r.3 }
            return l.4 < r.4
        }
        .map(\.element.element)
}

func runOsascript(_ script: String) -> (exitCode: Int32, stdout: String, stderr: String) {
    let proc = Process()
    proc.executableURL = URL(fileURLWithPath: "/usr/bin/osascript")
    proc.arguments = ["-e", script]
    let outPipe = Pipe()
    let errPipe = Pipe()
    proc.standardOutput = outPipe
    proc.standardError = errPipe
    do {
        try proc.run()
        proc.waitUntilExit()
        let outStr = String(data: outPipe.fileHandleForReading.readDataToEndOfFile(), encoding: .utf8) ?? ""
        let errStr = String(data: errPipe.fileHandleForReading.readDataToEndOfFile(), encoding: .utf8) ?? ""
        return (proc.terminationStatus, outStr.trimmingCharacters(in: .whitespacesAndNewlines), errStr.trimmingCharacters(in: .whitespacesAndNewlines))
    } catch {
        return (-1, "", "\(error)")
    }
}

func runSystemEventsMenuBarQuery(processName: String) -> [[String: Any]] {
    let escaped = processName.replacingOccurrences(of: "\"", with: "\\\"")
    let script = """
    tell application "System Events"
        tell process "\(escaped)"
            set outLines to {}
            set mbItems to every menu bar item of menu bar 2
            repeat with idx from 1 to count of mbItems
                set mbi to item idx of mbItems
                set tName to ""
                set tTitle to ""
                set tDesc to ""
                set tVal to ""
                set pX to 0
                set pY to 0
                set sW to 0
                set sH to 0
                try
                    set v to name of mbi
                    if v is not missing value then set tName to v as text
                end try
                try
                    set v to title of mbi
                    if v is not missing value then set tTitle to v as text
                end try
                try
                    set v to description of mbi
                    if v is not missing value then set tDesc to v as text
                end try
                try
                    set v to value of mbi
                    if v is not missing value then set tVal to v as text
                end try
                try
                    set p to position of mbi
                    set pX to item 1 of p
                    set pY to item 2 of p
                end try
                try
                    set sz to size of mbi
                    set sW to item 1 of sz
                    set sH to item 2 of sz
                end try
                set end of outLines to (idx as text) & "\t" & tName & "\t" & tTitle & "\t" & tDesc & "\t" & tVal & "\t" & (pX as text) & "\t" & (pY as text) & "\t" & (sW as text) & "\t" & (sH as text)
            end repeat
            set AppleScript's text item delimiters to linefeed
            return outLines as text
        end tell
    end tell
    """
    let res = runOsascript(script)
    guard res.exitCode == 0, !res.stdout.isEmpty else {
        return []
    }
    var items: [[String: Any]] = []
    for line in res.stdout.components(separatedBy: .newlines) where !line.isEmpty {
        let cols = line.components(separatedBy: "\t")
        if cols.count < 9 {
            continue
        }
        let name = cols[1]
        let title = cols[2]
        let desc = cols[3]
        let val = cols[4]
        let x = Double(cols[5]) ?? 0
        let y = Double(cols[6]) ?? 0
        let w = Double(cols[7]) ?? 0
        let h = Double(cols[8]) ?? 0
        let text = [title, val, desc, name].first { !$0.isEmpty } ?? ""
        items.append([
            "id": NSNull(),
            "role": "AXMenuBarItem",
            "title": title.isEmpty ? name : title,
            "description": desc,
            "value": val,
            "text": text,
            "frame": ["x": x, "y": y, "width": w, "height": h],
        ])
    }
    return items
}

func parseArgs(_ rawArgs: [String]) -> (subcommand: String, target: TargetOptions, flags: [String: String], boolFlags: Set<String>)? {
    guard let subcommand = rawArgs.first else {
        return nil
    }
    var target = TargetOptions()
    var flags: [String: String] = [:]
    var boolFlags = Set<String>()

    var idx = 1
    let booleanFlagNames: Set<String> = [
        "--strict", "--all", "--allow-cgevent", "--submit", "--include-menubar", "--help", "-h",
    ]
    while idx < rawArgs.count {
        let arg = rawArgs[idx]
        if booleanFlagNames.contains(arg) {
            boolFlags.insert(arg)
            idx += 1
            continue
        }
        if arg.hasPrefix("--") {
            guard idx + 1 < rawArgs.count else {
                writeStderr("Missing value for flag: \(arg)")
                return nil
            }
            let val = rawArgs[idx + 1]
            switch arg {
            case "--pid":
                guard let parsedPid = Int32(val) else {
                    writeStderr("Invalid --pid: \(val)")
                    return nil
                }
                target.pid = parsedPid
            case "--bundle-id":
                target.bundleId = val
                target.hasExplicitBundleOrName = true
            case "--app-name":
                target.appName = val
                target.hasExplicitBundleOrName = true
            default:
                flags[arg] = val
            }
            idx += 2
            continue
        }
        writeStderr("Unexpected argument: \(arg)")
        return nil
    }

    return (subcommand, target, flags, boolFlags)
}

func buildMatchCriteria(_ flags: [String: String]) -> MatchCriteria {
    var c = MatchCriteria()
    c.exactId = flags["--id"]
    c.idContains = flags["--id-contains"]
    if let m = flags["--match"], !m.isEmpty {
        c.matchSubstrings.append(m)
    }
    if let anyM = flags["--any-match"], !anyM.isEmpty {
        for part in anyM.split(separator: "|", omittingEmptySubsequences: true) {
            c.matchSubstrings.append(String(part))
        }
    }
    c.role = flags["--role"]
    c.windowTitle = flags["--window-title"]
    c.windowId = flags["--window-id"]
    if let tStr = flags["--timeout"], let t = Double(tStr) {
        c.timeout = max(0.0, t)
    }
    return c
}

func postReturnKeyEvent() -> Bool {
    guard !isActivationSuppressed() else {
        return false
    }
    guard let src = CGEventSource(stateID: .hidSystemState),
          let down = CGEvent(keyboardEventSource: src, virtualKey: 36, keyDown: true),
          let up = CGEvent(keyboardEventSource: src, virtualKey: 36, keyDown: false) else {
        return false
    }
    down.post(tap: .cghidEventTap)
    up.post(tap: .cghidEventTap)
    return true
}

func postMouseClick(at frame: RectInfo) -> Bool {
    guard !isActivationSuppressed() else {
        return false
    }
    let pt = CGPoint(x: frame.x + frame.width / 2.0, y: frame.y + frame.height / 2.0)
    guard let src = CGEventSource(stateID: .hidSystemState),
          let down = CGEvent(mouseEventSource: src, mouseType: .leftMouseDown, mouseCursorPosition: pt, mouseButton: .left),
          let up = CGEvent(mouseEventSource: src, mouseType: .leftMouseUp, mouseCursorPosition: pt, mouseButton: .left) else {
        return false
    }
    down.post(tap: .cghidEventTap)
    up.post(tap: .cghidEventTap)
    return true
}

func resolveTargetWindow(_ appElement: AXUIElement, windowTitle: String?, windowId: String?) -> AXUIElement? {
    var candidates: [AXUIElement] = []
    var seen = Set<AXBox>()

    func appendUnique(_ win: AXUIElement?) {
        guard let win else { return }
        let box = AXBox(element: win)
        if seen.insert(box).inserted {
            candidates.append(win)
        }
    }

    for win in axElementArray(appElement, kAXWindowsAttribute as String) {
        appendUnique(win)
    }
    appendUnique(axElement(appElement, kAXMainWindowAttribute as String))
    appendUnique(axElement(appElement, kAXFocusedWindowAttribute as String))

    let filtered = candidates.filter { win in
        if let wt = windowTitle, !wt.isEmpty {
            let title = axString(win, kAXTitleAttribute as String) ?? ""
            if !title.localizedCaseInsensitiveContains(wt) {
                return false
            }
        }
        if let wid = windowId, !wid.isEmpty {
            let ident = axString(win, kAXIdentifierAttribute as String) ?? ""
            if ident != wid {
                return false
            }
        }
        return true
    }

    if let valid = filtered.first(where: {
        guard let frame = axFrame($0) else { return false }
        return frame.width > 0 && frame.height > 0
    }) {
        return valid
    }
    return filtered.first
}

func findCloseButton(_ win: AXUIElement) -> AXUIElement? {
    if let closeBtn = axElement(win, kAXCloseButtonAttribute as String) {
        return closeBtn
    }
    var queue: [(AXUIElement, Int)] = [(win, 0)]
    var visited = Set<AXBox>()
    while !queue.isEmpty {
        let (node, depth) = queue.removeFirst()
        let box = AXBox(element: node)
        guard visited.insert(box).inserted else { continue }
        let subrole = axString(node, kAXSubroleAttribute as String) ?? ""
        if subrole == (kAXCloseButtonSubrole as String) {
            return node
        }
        if depth < 3 {
            for child in axChildren(node) {
                queue.append((child, depth + 1))
            }
        }
    }
    return nil
}

func dumpElementsFromRoot(_ root: AXUIElement, maxDepth: Int, includeRoot: Bool = false) -> [[String: Any]] {
    let winFrame = axFrame(root)
    var collected: [[String: Any]] = []
    var visited = Set<AXBox>()

    let interactiveRoles: Set<String> = [
        "AXButton", "AXTextField", "AXTextArea", "AXCheckBox", "AXRadioButton",
        "AXPopUpButton", "AXComboBox", "AXStaticText", "AXMenuItem", "AXMenuBarItem",
        "AXLink", "AXTabGroup", "AXSegmentedControl", "AXDisclosureTriangle",
    ]

    func walk(_ node: AXUIElement, depth: Int, insideScrollArea: Bool, scrollFrame: RectInfo?) {
        if depth > maxDepth {
            return
        }
        let box = AXBox(element: node)
        guard visited.insert(box).inserted else {
            return
        }

        let role = axString(node, kAXRoleAttribute as String) ?? ""
        if role == "AXScrollBar" {
            return
        }
        let isScrollArea = (role == "AXScrollArea")
        let nextInScroll = insideScrollArea || isScrollArea
        let nextScrollFrame = isScrollArea ? (axFrame(node) ?? scrollFrame) : scrollFrame

        let idVal = axString(node, kAXIdentifierAttribute as String)
        let titleVal = axString(node, kAXTitleAttribute as String)
        let valueVal = axString(node, kAXValueAttribute as String)
        let descVal = axString(node, kAXDescriptionAttribute as String)
        let hasTextOrId = (idVal != nil && !idVal!.isEmpty)
            || (titleVal != nil && !titleVal!.isEmpty)
            || (valueVal != nil && !valueVal!.isEmpty)
            || (descVal != nil && !descVal!.isEmpty)

        if (includeRoot || depth > 0) && (hasTextOrId || interactiveRoles.contains(role)) {
            let isEmptyStaticText = (role == "AXStaticText" && !hasTextOrId)
            let frame = axFrame(node)
            var clipped = false
            if !isEmptyStaticText {
                if let f = frame {
                    let isOffscreenVirtualizedZero: Bool = {
                        guard insideScrollArea, f.width == 0, f.height == 0 else {
                            return false
                        }
                        if let sf = scrollFrame {
                            if f.x < sf.minX - 2.0 || f.x > sf.maxX + 2.0
                                || f.y < sf.minY - 2.0 || f.y > sf.maxY + 2.0 {
                                return true
                            }
                        }
                        if let wf = winFrame {
                            if f.x < wf.minX - 2.0 || f.x > wf.maxX + 2.0
                                || f.y < wf.minY - 2.0 || f.y > wf.maxY + 2.0 {
                                return true
                            }
                        }
                        return false
                    }()

                    if (f.width <= 0 || f.height <= 0) && !isOffscreenVirtualizedZero {
                        clipped = true
                    } else if let wf = winFrame, !insideScrollArea {
                        if f.minX < wf.minX - 2.0 || f.maxX > wf.maxX + 2.0
                            || f.minY < wf.minY - 2.0 || f.maxY > wf.maxY + 2.0 {
                            clipped = true
                        }
                    }
                } else {
                    clipped = true
                }
            }

            collected.append([
                "id": idVal ?? NSNull(),
                "role": role,
                "title": titleVal ?? NSNull(),
                "value": valueVal ?? NSNull(),
                "description": descVal ?? NSNull(),
                "frame": frame?.jsonObject ?? NSNull(),
                "clipped": clipped,
            ])
        }

        for child in axChildren(node) {
            walk(child, depth: depth + 1, insideScrollArea: nextInScroll, scrollFrame: nextScrollFrame)
        }
    }

    walk(root, depth: 0, insideScrollArea: false, scrollFrame: nil)
    return collected
}

func runMain() -> Int32 {
    let args = Array(CommandLine.arguments.dropFirst())
    if let first = args.first, first == "--help" || first == "-h" {
        print("ax_probe subcommands: check-trusted, list-windows, wait-window, resize-window, close-window, menubar-status, click-menubar, find, click, set-value, dump-texts, check-bounds")
        return 0
    }

    guard let parsed = parseArgs(args) else {
        writeStderr("Usage: ax_probe <subcommand> [options]")
        return 2
    }

    let subcmd = parsed.subcommand
    let knownSubcommands: Set<String> = [
        "check-trusted", "list-windows", "wait-window", "resize-window", "close-window",
        "menubar-status", "click-menubar", "find", "click", "set-value", "dump-texts", "check-bounds",
    ]
    guard knownSubcommands.contains(subcmd) else {
        writeStderr("Unknown subcommand: \(subcmd)")
        return 2
    }

    if parsed.boolFlags.contains("--help") || parsed.boolFlags.contains("-h") {
        print("ax_probe subcommands: check-trusted, list-windows, wait-window, resize-window, close-window, menubar-status, click-menubar, find, click, set-value, dump-texts, check-bounds")
        return 0
    }

    let flags = parsed.flags
    let boolFlags = parsed.boolFlags

    if subcmd == "check-trusted" {
        let trusted = AXIsProcessTrusted()
        printJSON(["trusted": trusted])
        if boolFlags.contains("--strict") && !trusted {
            return 3
        }
        return 0
    }

    guard let resolved = resolveApplication(parsed.target) else {
        printJSON(["error": "Target application not running"])
        return 1
    }

    let appElement = AXUIElementCreateApplication(resolved.pid)

    switch subcmd {
    case "list-windows":
        let windows = axElementArray(appElement, kAXWindowsAttribute as String)
        let mainWin = axElement(appElement, kAXMainWindowAttribute as String)
        let focusedWin = axElement(appElement, kAXFocusedWindowAttribute as String)
        let out = windows.enumerated().map { idx, win in
            windowDict(win, index: idx, mainWin: mainWin, focusedWin: focusedWin)
        }
        printJSON(out)
        return 0

    case "wait-window":
        let titleContains = flags["--title-contains"]
        let targetId = flags["--id"]
        let timeout = max(0.1, Double(flags["--timeout"] ?? "10.0") ?? 10.0)
        let deadline = Date().addingTimeInterval(timeout)

        while true {
            let windows = axElementArray(appElement, kAXWindowsAttribute as String)
            let mainWin = axElement(appElement, kAXMainWindowAttribute as String)
            let focusedWin = axElement(appElement, kAXFocusedWindowAttribute as String)
            for (idx, win) in windows.enumerated() {
                guard let frame = axFrame(win), frame.width > 0 && frame.height > 0 else {
                    continue
                }
                if let tc = titleContains, !tc.isEmpty {
                    let title = axString(win, kAXTitleAttribute as String) ?? ""
                    if !title.localizedCaseInsensitiveContains(tc) {
                        continue
                    }
                }
                if let tid = targetId, !tid.isEmpty {
                    let ident = axString(win, kAXIdentifierAttribute as String) ?? ""
                    if ident != tid {
                        continue
                    }
                }
                printJSON([
                    "found": true,
                    "window": windowDict(win, index: idx, mainWin: mainWin, focusedWin: focusedWin),
                ])
                return 0
            }
            if Date() >= deadline {
                printJSON(["found": false, "error": "timeout"])
                return 1
            }
            Thread.sleep(forTimeInterval: 0.1)
        }

    case "menubar-status":
        let timeout = max(0.1, Double(flags["--timeout"] ?? "5.0") ?? 5.0)
        let deadline = Date().addingTimeInterval(timeout)

        while true {
            if let extrasBar = collectExtrasMenuBar(appElement) {
                let children = axChildren(extrasBar)
                if !children.isEmpty {
                    let items: [[String: Any]] = children.map { item in
                        let idVal = axString(item, kAXIdentifierAttribute as String)
                        let roleVal = axString(item, kAXRoleAttribute as String) ?? "AXMenuBarItem"
                        let titleVal = axString(item, kAXTitleAttribute as String) ?? ""
                        let descVal = axString(item, kAXDescriptionAttribute as String) ?? ""
                        let valStr = axString(item, kAXValueAttribute as String) ?? ""
                        let descText = descendantTextSummary(item)
                        let text = [descText, titleVal, valStr, descVal].first { !$0.isEmpty } ?? ""
                        return [
                            "id": idVal ?? NSNull(),
                            "role": roleVal,
                            "title": titleVal,
                            "description": descVal,
                            "value": valStr,
                            "text": text,
                            "frame": axFrame(item)?.jsonObject ?? NSNull(),
                        ]
                    }
                    printJSON([
                        "found": true,
                        "source": "AXExtrasMenuBar",
                        "items": items,
                    ])
                    return 0
                }
            }

            if !isActivationSuppressed(), let appName = resolved.appName, !appName.isEmpty {
                let seItems = runSystemEventsMenuBarQuery(processName: appName)
                if !seItems.isEmpty {
                    printJSON([
                        "found": true,
                        "source": "SystemEvents",
                        "items": seItems,
                    ])
                    return 0
                }
            }

            if Date() >= deadline {
                printJSON(["found": false, "items": []])
                return 1
            }
            Thread.sleep(forTimeInterval: 0.1)
        }

    case "click-menubar":
        let criteria = buildMatchCriteria(flags)
        let targetIndex = Int(flags["--index"] ?? "0") ?? 0
        if let extrasBar = collectExtrasMenuBar(appElement) {
            let children = axChildren(extrasBar)
            var chosen: AXUIElement?
            if criteria.exactId != nil || !criteria.matchSubstrings.isEmpty {
                chosen = children.first { item in
                    if let exactId = criteria.exactId, !exactId.isEmpty {
                        if (axString(item, kAXIdentifierAttribute as String) ?? "") == exactId {
                            return true
                        }
                    }
                    if !criteria.matchSubstrings.isEmpty {
                        let summary = [
                            axString(item, kAXIdentifierAttribute as String) ?? "",
                            axString(item, kAXTitleAttribute as String) ?? "",
                            axString(item, kAXDescriptionAttribute as String) ?? "",
                            axString(item, kAXValueAttribute as String) ?? "",
                            descendantTextSummary(item),
                        ].joined(separator: " ")
                        return criteria.matchSubstrings.contains { summary.localizedCaseInsensitiveContains($0) }
                    }
                    return false
                }
            } else if targetIndex >= 0 && targetIndex < children.count {
                chosen = children[targetIndex]
            }

            if let item = chosen {
                let err = AXUIElementPerformAction(item, kAXPressAction as CFString)
                if err == .success {
                    let waitDeadline = Date().addingTimeInterval(1.5)
                    var retried = false
                    while collectPopoverRoots(appElement).isEmpty && Date() < waitDeadline {
                        Thread.sleep(forTimeInterval: 0.05)
                        if !retried && waitDeadline.timeIntervalSinceNow <= 1.0 {
                            retried = true
                            _ = AXUIElementPerformAction(item, kAXPressAction as CFString)
                        }
                    }
                    printJSON([
                        "clicked": true,
                        "method": "AXPress",
                        "item": elementSummary(item),
                    ])
                    return 0
                }
            }
        }

        if !isActivationSuppressed(), let appName = resolved.appName, !appName.isEmpty {
            let escaped = appName.replacingOccurrences(of: "\"", with: "\\\"")
            let appleIdx = max(1, targetIndex + 1)
            let script = """
            tell application "System Events"
                tell process "\(escaped)"
                    click menu bar item \(appleIdx) of menu bar 2
                end tell
            end tell
            """
            let res = runOsascript(script)
            if res.exitCode == 0 {
                printJSON([
                    "clicked": true,
                    "method": "SystemEvents",
                    "item": ["index": targetIndex],
                ])
                return 0
            }
        }
        printJSON(["clicked": false, "error": "Menu bar item not found or click failed"])
        return 1

    case "find":
        let criteria = buildMatchCriteria(flags)
        let findAll = boolFlags.contains("--all")
        let deadline = Date().addingTimeInterval(criteria.timeout)

        while true {
            let roots = collectSearchRoots(appElement, windowTitle: criteria.windowTitle, windowId: criteria.windowId)
            let rawMatches = searchMatches(roots: roots, criteria: criteria)
            let matches = rawMatches.sorted { lhs, rhs in
                (lhs.inModalOverlay ? 0 : 1) < (rhs.inModalOverlay ? 0 : 1)
            }.map(\.element)
            if !matches.isEmpty {
                if findAll {
                    printJSON(matches.map { elementSummary($0) })
                } else {
                    printJSON(elementSummary(matches[0]))
                }
                return 0
            }
            if criteria.timeout <= 0 || Date() >= deadline {
                printJSON(["found": false, "error": "Element not found"])
                return 1
            }
            Thread.sleep(forTimeInterval: 0.1)
        }

    case "click":
        let criteria = buildMatchCriteria(flags)
        let allowCGEvent = boolFlags.contains("--allow-cgevent")
        let deadline = Date().addingTimeInterval(criteria.timeout)

        if !isActivationSuppressed() && collectPopoverRoots(appElement).isEmpty {
            resolved.runningApp?.activate()
        }

        var lastTargetEl: AXUIElement?
        var didScrollToVisible = false
        while true {
            let roots = collectSearchRoots(appElement, windowTitle: criteria.windowTitle, windowId: criteria.windowId)
            let matches = rankClickMatches(searchMatches(roots: roots, criteria: criteria), criteria: criteria)
            if !matches.isEmpty {
                lastTargetEl = matches[0]
                if !didScrollToVisible,
                   let firstFrame = axFrame(matches[0]),
                   (firstFrame.width <= 0 || firstFrame.height <= 0),
                   scrollElementToVisible(matches[0]) {
                    didScrollToVisible = true
                    Thread.sleep(forTimeInterval: 0.15)
                    continue
                }
                for targetEl in matches {
                    let actions = axActions(targetEl)
                    for preferred in [kAXPressAction as String, kAXConfirmAction as String, kAXPickAction as String] {
                        if actions.contains(preferred) || preferred == (kAXPressAction as String) {
                            if AXUIElementPerformAction(targetEl, preferred as CFString) == .success {
                                printJSON([
                                    "clicked": true,
                                    "action": preferred,
                                    "element": elementSummary(targetEl),
                                ])
                                return 0
                            }
                        }
                    }
                    if allowCGEvent && !isActivationSuppressed(), let frame = axFrame(targetEl), postMouseClick(at: frame) {
                        printJSON([
                            "clicked": true,
                            "action": "CGEvent",
                            "element": elementSummary(targetEl),
                        ])
                        return 0
                    }
                }
                if !didScrollToVisible, scrollElementToVisible(matches[0]) {
                    didScrollToVisible = true
                    Thread.sleep(forTimeInterval: 0.15)
                    continue
                }
                let firstRole = axString(matches[0], kAXRoleAttribute as String)
                let transientElement = (firstRole == nil || firstRole == "AXTextField")
                if !transientElement || criteria.timeout <= 0 || Date() >= deadline {
                    break
                }
            } else if criteria.timeout <= 0 || Date() >= deadline {
                break
            }
            Thread.sleep(forTimeInterval: 0.1)
        }

        guard let targetEl = lastTargetEl else {
            printJSON(["clicked": false, "error": "Element not found"])
            return 1
        }

        printJSON(["clicked": false, "error": "No supported click action succeeded", "element": elementSummary(targetEl)])
        return 1

    case "set-value":
        guard let newValue = flags["--value"] else {
            writeStderr("set-value requires --value <str>")
            return 2
        }
        let criteria = buildMatchCriteria(flags)
        let doSubmit = boolFlags.contains("--submit")
        let deadline = Date().addingTimeInterval(criteria.timeout)

        if !isActivationSuppressed() {
            resolved.runningApp?.activate()
        }

        var foundElement: AXUIElement?
        while true {
            let roots = collectSearchRoots(appElement, windowTitle: criteria.windowTitle, windowId: criteria.windowId)
            let matches = rankTextMatches(searchMatches(roots: roots, criteria: criteria), criteria: criteria)
            if let first = matches.first {
                foundElement = first
                break
            }
            if criteria.timeout <= 0 || Date() >= deadline {
                break
            }
            Thread.sleep(forTimeInterval: 0.1)
        }

        guard let targetEl = foundElement else {
            printJSON(["set": false, "error": "Element not found"])
            return 1
        }

        _ = AXUIElementSetAttributeValue(targetEl, kAXFocusedAttribute as CFString, kCFBooleanTrue)
        let setErr = AXUIElementSetAttributeValue(targetEl, kAXValueAttribute as CFString, newValue as CFString)
        guard setErr == .success else {
            printJSON(["set": false, "error": "AXUIElementSetAttributeValue failed with code \(setErr.rawValue)"])
            return 1
        }

        if doSubmit {
            let confirmErr = AXUIElementPerformAction(targetEl, kAXConfirmAction as CFString)
            if confirmErr != .success && !isActivationSuppressed() {
                _ = postReturnKeyEvent()
            }
        }

        printJSON([
            "set": true,
            "value": newValue,
            "element": elementSummary(targetEl),
        ])
        return 0

    case "dump-texts":
        let windowTitle = flags["--window-title"]
        let windowId = flags["--window-id"]
        let includeMenubar = boolFlags.contains("--include-menubar")
        let maxDepth = Int(flags["--max-depth"] ?? "32") ?? 32

        var roots = collectSearchRoots(appElement, windowTitle: windowTitle, windowId: windowId)
        if includeMenubar, let extrasBar = collectExtrasMenuBar(appElement) {
            roots.append(extrasBar)
        }

        var allRows: [[String: Any]] = []
        for root in roots {
            allRows.append(contentsOf: dumpElementsFromRoot(root, maxDepth: maxDepth, includeRoot: includeMenubar))
        }
        printJSON(allRows)
        return 0

    case "check-bounds":
        let windowTitle = flags["--window-title"]
        let windowId = flags["--window-id"]
        let maxDepth = Int(flags["--max-depth"] ?? "32") ?? 32

        let roots = collectSearchRoots(appElement, windowTitle: windowTitle, windowId: windowId)
        var validWindows: [[String: Any]] = []
        var allElements: [[String: Any]] = []
        var clippedElements: [[String: Any]] = []

        for (idx, root) in roots.enumerated() {
            if let wf = axFrame(root), wf.width > 0 && wf.height > 0 {
                validWindows.append([
                    "index": idx,
                    "id": axString(root, kAXIdentifierAttribute as String) ?? NSNull(),
                    "title": axString(root, kAXTitleAttribute as String) ?? "",
                    "role": axString(root, kAXRoleAttribute as String) ?? "",
                    "frame": wf.jsonObject,
                ])
            }
            let dumped = dumpElementsFromRoot(root, maxDepth: maxDepth)
            for item in dumped {
                allElements.append(item)
                if let isClipped = item["clipped"] as? Bool, isClipped {
                    clippedElements.append(item)
                }
            }
        }

        let ok = !validWindows.isEmpty && clippedElements.isEmpty
        printJSON([
            "ok": ok,
            "total_elements": allElements.count,
            "clipped_count": clippedElements.count,
            "clipped_elements": clippedElements,
            "windows": validWindows,
        ])
        return ok ? 0 : 1

    case "resize-window":
        guard let wStr = flags["--width"], let width = Double(wStr), width > 0,
              let hStr = flags["--height"], let height = Double(hStr), height > 0 else {
            writeStderr("resize-window requires positive --width and --height")
            return 2
        }
        let windowTitle = flags["--window-title"]
        let windowId = flags["--window-id"]
        let timeout = max(0.0, Double(flags["--timeout"] ?? "3.0") ?? 3.0)
        let deadline = Date().addingTimeInterval(timeout)

        var targetWin: AXUIElement?
        while true {
            if let found = resolveTargetWindow(appElement, windowTitle: windowTitle, windowId: windowId) {
                targetWin = found
                break
            }
            if timeout <= 0 || Date() >= deadline {
                break
            }
            Thread.sleep(forTimeInterval: 0.1)
        }

        guard let win = targetWin else {
            printJSON(["ok": false, "resized": false, "error": "Target window not found"])
            return 1
        }

        if let xStr = flags["--x"], let xVal = Double(xStr),
           let yStr = flags["--y"], let yVal = Double(yStr) {
            var pt = CGPoint(x: xVal, y: yVal)
            if let posVal = AXValueCreate(.cgPoint, &pt) {
                let posErr = AXUIElementSetAttributeValue(win, kAXPositionAttribute as CFString, posVal)
                if posErr != .success {
                    printJSON(["ok": false, "resized": false, "error": "kAXPositionAttribute failed with code \(posErr.rawValue)"])
                    return 1
                }
            }
        }

        var sz = CGSize(width: width, height: height)
        guard let sizeVal = AXValueCreate(.cgSize, &sz) else {
            printJSON(["ok": false, "resized": false, "error": "AXValueCreate(.cgSize) failed"])
            return 1
        }
        let sizeErr = AXUIElementSetAttributeValue(win, kAXSizeAttribute as CFString, sizeVal)
        if sizeErr != .success {
            printJSON(["ok": false, "resized": false, "error": "kAXSizeAttribute failed with code \(sizeErr.rawValue)"])
            return 1
        }
        let frameObj: Any = axFrame(win)?.jsonObject ?? NSNull()
        printJSON([
            "ok": true,
            "resized": true,
            "frame": frameObj,
        ])
        return 0

    case "close-window":
        let windowTitle = flags["--window-title"]
        let windowId = flags["--window-id"]
        let timeout = max(0.0, Double(flags["--timeout"] ?? "3.0") ?? 3.0)
        let deadline = Date().addingTimeInterval(timeout)

        var targetWin: AXUIElement?
        while true {
            if let found = resolveTargetWindow(appElement, windowTitle: windowTitle, windowId: windowId) {
                targetWin = found
                break
            }
            if timeout <= 0 || Date() >= deadline {
                break
            }
            Thread.sleep(forTimeInterval: 0.1)
        }

        guard let win = targetWin else {
            printJSON(["ok": false, "closed": false, "error": "Target window not found"])
            return 1
        }
        guard let closeBtn = findCloseButton(win) else {
            printJSON(["ok": false, "closed": false, "error": "Window close button not found"])
            return 1
        }
        let closeErr = AXUIElementPerformAction(closeBtn, kAXPressAction as CFString)
        if closeErr != .success {
            printJSON(["ok": false, "closed": false, "error": "AXPress on close button failed with code \(closeErr.rawValue)"])
            return 1
        }
        printJSON([
            "ok": true,
            "closed": true,
        ])
        return 0

    default:
        writeStderr("Unknown subcommand: \(subcmd)")
        return 2
    }
}

exit(runMain())
