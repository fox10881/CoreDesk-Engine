content = open('crates/app/src/app/mod.rs', encoding='utf8').read()

# handle arm before WindowGone (if not already added)
if 'ToggleShellPanel' not in content:
    old_arm = "            Command::SettingsActivated => self.query_store_startup(),"
    new_arm = """            Command::SettingsActivated => self.query_store_startup(),
            Command::ToggleShellPanel { panel, bar } => self.toggle_shell_panel(panel, bar),"""
    assert old_arm in content, 'arm site'
    content = content.replace(old_arm, new_arm, 1)

# method before fn handle
anchor = '    fn handle(&mut self, cmd: Command) {'
i = content.find(anchor)
assert i > 0, 'handle site'
method = '''    /// Toggles the shell panel for a band click — our own start menu,
    /// notification center, or quick settings, replacing Windows' flyouts
    /// while the native band owns the strip. Same-kind click closes;
    /// a different kind swaps. Mirrors the design lab's toggle semantics.
    fn toggle_shell_panel(&mut self, kind: crate::band::PreviewPanel, bar: HWND) {
        let old = self.shell_panel.take();
        let toggle = old
            .as_ref()
            .is_some_and(|p| p.kind == kind && p.window.is_visible());
        drop(old);
        if toggle {
            return;
        }
        let style = self.state.config.settings.taskbar_style.clone();
        self.shell_panel = crate::panels::popup::Popup::open(
            &self.shell_panel_class,
            &self.render_stack,
            bar,
            kind,
            self.shell_start_pins.clone(),
            &style,
        )
        .ok();
    }

'''
content = content[:i] + method + content[i:]
open('crates/app/src/app/mod.rs', 'w', encoding='utf8', newline='').write(content)
print('handler wired')
