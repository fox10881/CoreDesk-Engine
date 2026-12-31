content = open('crates/app/src/band.rs', encoding='utf8').read()

# 1. panel dispatch fires in production too, not only in the design-lab preview
old_gate = """                            if c.preview
                                && let Some(panel) = match hit {
                                    Some(Region::Start) => Some(PreviewPanel::Start),
                                    Some(Region::Clock) => Some(PreviewPanel::Notifications),
                                    Some(Region::Status(_)) => Some(PreviewPanel::Controls),
                                    _ => None,
                                }
                            {
                                c.events.preview_panel(hwnd, panel);
                                return Some(0);
                            }"""
new_gate = """                            if let Some(panel) = match hit {
                                Some(Region::Start) => Some(PreviewPanel::Start),
                                Some(Region::Clock) => Some(PreviewPanel::Notifications),
                                Some(Region::Status(_)) => Some(PreviewPanel::Controls),
                                _ => None,
                            } {
                                c.events.preview_panel(hwnd, panel);
                                return Some(0);
                            }"""
assert old_gate in content, 'gate'
content = content.replace(old_gate, new_gate, 1)

# 2. activate() keeps only task focus — shell flyouts are replaced by our panels
i = content.find('/// Opens the native flyout for a band region.')
j = content.find('fn activate(')
assert i > 0 and j > i
# find the end of activate(): the closing brace before the next top-level item
tail = content[j:]
# match arms span to the closing of the fn — locate by the next fn/item after activate
import re
m = re.search(r'\n\}\n\n', tail)
assert m, 'activate end'
end = j + m.end() - 1
new_activate = '''/// Focuses the task a band click resolved to. The shell flyouts that used
/// to hang off Start/clock/status regions are replaced by our own panels —
/// the band dispatches `preview_panel` for them before ever reaching here.
fn activate(region: Option<Region>, hwnd: HWND, task: Option<(HWND, bool, String)>) {
    let _ = hwnd;
    if let (Some(Region::Task(_)), Some((tw, minimized, title))) = (region, task) {
        focus_task(tw, minimized, &title);
    }
}
'''
content = content[:i] + new_activate + content[end:]
open('crates/app/src/band.rs', 'w', encoding='utf8', newline='').write(content)
print('band.rs rewired')
