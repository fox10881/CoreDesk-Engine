content = open('crates/app/examples/pbz/panels.rs', encoding='utf8').read()

# 1. remove the early power-menu paint
old_paint = """            if self.power_menu {
                glass_box(rect(mid - 142., h - 150., 284., 68.), self.radius)?;
                s.draw_text(
                    if self.power_confirm.is_some() {
                        "Confirm       Cancel"
                    } else {
                        "Restart       Shut down"
                    },
                    &normal,
                    &rect(mid - 125., h - 136., 250., 42.),
                    &ink,
                );
            }
"""
assert old_paint in content, 'early paint not found'
content = content.replace(old_paint, '', 1)

# 2. paint it last, opaque — after the strip buttons, before the final Ok(())
tail = """            for (x, g, radius) in [
                (w - 142., "\\u{E713}", self.radius),
                (w - 88., "\\u{E7E8}", 21.),
            ] {
                let area = rect(x, h - 66., 42., 42.);
                glass_box(area, radius)?;
                s.draw_text(g, &icon, &area, &ink);
            }
            Ok(())"""
assert tail in content, 'tail not found'
new_tail = """            for (x, g, radius) in [
                (w - 142., "\\u{E713}", self.radius),
                (w - 88., "\\u{E7E8}", 21.),
            ] {
                let area = rect(x, h - 66., 42., 42.);
                glass_box(area, radius)?;
                s.draw_text(g, &icon, &area, &ink);
            }
            if self.power_menu {
                let menu = rect(mid - 142., h - 150., 284., 68.);
                let base = s.create_solid_brush(self.glass)?;
                s.fill_rounded_rect(&RoundedRect::uniform(menu, self.radius), &base);
                s.fill_rounded_rect(&RoundedRect::uniform(menu, self.radius), &tint);
                crate::outline(s, menu, self.radius)?;
                s.draw_text(
                    if self.power_confirm.is_some() {
                        "Confirm       Cancel"
                    } else {
                        "Restart       Shut down"
                    },
                    &normal,
                    &rect(mid - 125., h - 136., 250., 42.),
                    &ink,
                );
            }
            Ok(())"""
content = content.replace(tail, new_tail, 1)
open('crates/app/examples/pbz/panels.rs', 'w', encoding='utf8').write(content)
print('patched')
