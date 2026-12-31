content = open('crates/app/examples/pbz/center.rs', encoding='utf8').read()
old = 'let small = TextFormat::new("Segoe UI", 11.)?;'
new = 'let small = TextFormat::new("Segoe UI", 11.)?;\n        let body = TextFormat::new("Segoe UI", 12.)?;'
assert old in content, 'small not found'
content = content.replace(old, new, 1)
old2 = """                let detail = crate::ellipsize(&item.detail, &normal, w - 42., detail_h);
                s.draw_text(&detail, &normal, &rect(21., detail_top, w - 42., detail_h), &dim);"""
new2 = """                let detail = crate::ellipsize(&item.detail, &body, w - 42., detail_h);
                s.draw_text(&detail, &body, &rect(21., detail_top, w - 42., detail_h), &dim);"""
assert old2 in content, 'detail not found'
content = content.replace(old2, new2, 1)
open('crates/app/examples/pbz/center.rs', 'w', encoding='utf8').write(content)
print('patched')
