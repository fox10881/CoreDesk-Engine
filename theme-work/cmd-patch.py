content = open('crates/app/src/commands.rs', encoding='utf8').read()

# new variant after WindowGone
old = """    /// A window was destroyed (unregister).
    WindowGone(HWND),"""
new = """    /// A window was destroyed (unregister).
    WindowGone(HWND),
    /// The native band's start/clock/status regions were clicked: toggle our
    /// own shell panel for that region (replaces Windows' flyouts).
    ToggleShellPanel {
        panel: crate::band::PreviewPanel,
        bar: HWND,
    },"""
assert old in content, 'variant site'
content = content.replace(old, new, 1)

# implement preview_panel in the BandEvents impl
old_impl = """impl crate::band::BandEvents for CommandQueue {
    fn window_gone(&self, hwnd: HWND) {
        self.push(Command::WindowGone(hwnd));
    }

    fn device_lost(&self) {
        self.push(Command::DeviceLost);
    }
}"""
new_impl = """impl crate::band::BandEvents for CommandQueue {
    fn window_gone(&self, hwnd: HWND) {
        self.push(Command::WindowGone(hwnd));
    }

    fn device_lost(&self) {
        self.push(Command::DeviceLost);
    }

    fn preview_panel(&self, bar: HWND, panel: crate::band::PreviewPanel) {
        self.push(Command::ToggleShellPanel { panel, bar });
    }
}"""
assert old_impl in content, 'impl'
content = content.replace(old_impl, new_impl, 1)
open('crates/app/src/commands.rs', 'w', encoding='utf8', newline='').write(content)
print('commands.rs patched')
