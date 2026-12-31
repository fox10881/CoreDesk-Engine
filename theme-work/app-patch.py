content = open('crates/app/src/app/mod.rs', encoding='utf8').read()

# 1. struct fields after the band declaration
old_field = """    band: Option<crate::band::BandHost>,"""
new_field = """    band: Option<crate::band::BandHost>,
    /// The shell panel currently open over the band (start / notifications /
    /// quick settings) — our own replacement for Windows' flyouts. At most
    /// one exists; a second band click either toggles it closed or swaps it.
    shell_panel: Option<crate::panels::popup::Popup>,
    shell_panel_class: WindowClass,
    /// Start-menu pins for the shell panel (session-only for now — the
    /// platform's own pin store format is undocumented).
    shell_start_pins: Rc<RefCell<Vec<PathBuf>>>,
    render_stack: Rc<RenderStack>,"""
assert old_field in content, 'field site'
content = content.replace(old_field, new_field, 1)

# 2. register the panel class next to the band class
old_reg = "let band_class = crate::band::BandHost::register_class()?;"
new_reg = """let band_class = crate::band::BandHost::register_class()?;
        let shell_panel_class =
            WindowClass::register("CoreDeskEngine.PreviewPanel", ClassOptions::default())?;"""
assert old_reg in content, 'reg site'
content = content.replace(old_reg, new_reg, 1)

# 3. struct literal initialization after band: Some(...)
old_init = """            band: Some(crate::band::BandHost::new(
                band_class,
                stack.clone(),
                queue.clone(),
            )),"""
new_init = """            band: Some(crate::band::BandHost::new(
                band_class,
                stack.clone(),
                queue.clone(),
            )),
            shell_panel: None,
            shell_panel_class,
            shell_start_pins: Rc::new(RefCell::new(Vec::new())),
            render_stack: stack.clone(),"""
assert old_init in content, 'init site'
content = content.replace(old_init, new_init, 1)

open('crates/app/src/app/mod.rs', 'w', encoding='utf8', newline='').write(content)
print('app fields wired')
