content = open('crates/app/examples/taskbar-preview.rs', encoding='utf8').read()

# 1. consolidate module declarations
old_mods = '''#[path = "pbz/center.rs"]
mod center;
#[path = "pbz/controls.rs"]
mod controls;
#[path = "pbz/feed.rs"]
mod feed;
'''
assert old_mods in content, 'mods'
content = content.replace(old_mods, '', 1)

old_panels = '''#[path = "pbz/panels.rs"]
mod panels;
'''
new_panels = '''#[allow(dead_code)]
#[path = "../src/panels/mod.rs"]
mod panels;

const STYLE_ID: &str = "Phantom Blade Zero";
'''
assert old_panels in content, 'panels mod'
content = content.replace(old_panels, new_panels, 1)

# 2. drop the example-local theme helpers — the shared module owns them now
old_tp = '''fn theme_path(category: &str) -> std::path::PathBuf {
    const ID: &str = "Phantom Blade Zero";
    coredesk_core::styles_fs::resolve_file(category, ID).unwrap_or_else(|| {
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../styles")
            .join(category)
            .join(format!("{ID}.json"))
    })
}

fn theme(path: &std::path::Path) -> serde_json::Value {
    std::fs::read(path)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

'''
assert old_tp in content, 'theme helpers'
content = content.replace(old_tp, '', 1)

# 3. update Popup references and the open() call
content = content.replace('panels::Popup::open(&self.class, &self.stack, bar, kind, self.pins.clone()).ok()',
    'panels::popup::Popup::open(&self.class, &self.stack, bar, kind, self.pins.clone(), STYLE_ID).ok()')
content = content.replace('Option<panels::Popup>', 'Option<panels::popup::Popup>')

# 4. root band loading uses the shared helpers
old_use = 'let path = theme_path(coredesk_core::styles_fs::TASKBAR_DIR);'
new_use = 'let path = panels::style_path(coredesk_core::styles_fs::TASKBAR_DIR, STYLE_ID);'
assert old_use in content, 'band theme load'
content = content.replace(old_use, new_use, 1)
old_t = 'let style = coredesk_core::band_style::distill(&theme(&path));'
new_t = 'let style = coredesk_core::band_style::distill(&panels::theme_json(&path));'
assert old_t in content, 'theme call'
content = content.replace(old_t, new_t, 1)

open('crates/app/examples/taskbar-preview.rs', 'w', encoding='utf8', newline='').write(content)
print('example rewired')
