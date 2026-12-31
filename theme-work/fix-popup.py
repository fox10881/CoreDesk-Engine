content = open('crates/app/src/panels/popup.rs', encoding='utf8').read()

old_use = 'use crate::{band::PreviewPanel, controls::Controls, feed, theme, theme_path};'
new_use = '''use super::{controls::Controls, feed, style_path, theme_json};
use crate::band::PreviewPanel;'''
assert old_use in content, 'use line'
content = content.replace(old_use, new_use, 1)

# open() gains a style id parameter
old_sig = '''    pub fn open(
        class: &WindowClass,
        stack: &RenderStack,
        bar: HWND,
        kind: PreviewPanel,
        pins: Rc<RefCell<Vec<PathBuf>>>,
    ) -> Result<Self> {'''
new_sig = '''    pub fn open(
        class: &WindowClass,
        stack: &RenderStack,
        bar: HWND,
        kind: PreviewPanel,
        pins: Rc<RefCell<Vec<PathBuf>>>,
        style: &str,
    ) -> Result<Self> {'''
assert old_sig in content, 'sig'
content = content.replace(old_sig, new_sig, 1)

old_tp = '''        let path = theme_path(if start {
            styles_fs::START_MENU_DIR
        } else {
            styles_fs::NOTIFICATION_CENTER_DIR
        });
        let json = theme(&path);'''
new_tp = '''        let path = style_path(
            if start {
                styles_fs::START_MENU_DIR
            } else {
                styles_fs::NOTIFICATION_CENTER_DIR
            },
            style,
        );
        let json = theme_json(&path);'''
assert old_tp in content, 'theme_path call'
content = content.replace(old_tp, new_tp, 1)

open('crates/app/src/panels/popup.rs', 'w', encoding='utf8', newline='').write(content)
print('popup.rs fixed')
