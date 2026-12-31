content = open('crates/app/Cargo.toml', encoding='utf8').read()
old = """windows-core = { workspace = true }
windows = { workspace = true }
windows-future = { workspace = true }"""
new = """windows-core = { workspace = true }
windows = { workspace = true, features = ["UI_Notifications_Management", "ApplicationModel", "Foundation_Collections",
    "Networking_Connectivity", "UI_ViewManagement", "Win32_System_SystemInformation", "Win32_Media_Audio_Endpoints", "Win32_System_Com_StructuredStorage", "Win32_System_Variant"] }
windows-future = { workspace = true }"""
assert old in content, 'deps'
content = content.replace(old, new, 1)

# drop the redundant dev-dependencies override — main deps now carry the features
old_dev = """[dev-dependencies]
windows = { workspace = true, features = ["UI_Notifications_Management", "ApplicationModel", "Foundation_Collections",
    "Networking_Connectivity", "UI_ViewManagement", "Win32_System_SystemInformation", "Win32_Media_Audio_Endpoints", "Win32_System_Com_StructuredStorage", "Win32_System_Variant"] }
"""
assert old_dev in content, 'dev-deps'
content = content.replace(old_dev, '', 1)
open('crates/app/Cargo.toml', 'w', encoding='utf8', newline='').write(content)
print('Cargo.toml updated')
