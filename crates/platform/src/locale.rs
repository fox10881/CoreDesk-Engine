//! Windows display language (not the region/date-format preference) and
//! locale-correct short time/date formatting for the native band's clock.

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetUserDefaultUILanguage() -> u16;
}

pub fn ui_language() -> &'static str {
    // SAFETY: no arguments or pointers; available on every supported Windows version.
    let id = unsafe { GetUserDefaultUILanguage() };
    if matches!(id, 0x0404 | 0x0c04 | 0x1404) {
        return "zh-TW";
    }
    match id & 0x3ff {
        0x04 => "zh-CN",
        0x11 => "ja",
        0x12 => "ko",
        0x07 => "de",
        0x0c => "fr",
        0x0a => "es",
        0x16 => "pt-BR",
        0x19 => "ru",
        _ => "en",
    }
}

/// Locale-correct short time ("11:59 PM") and short date, formatted the way
/// the user's Windows region settings dictate — `TIME_NOSECONDS` +
/// `DATE_SHORTDATE` against the user locale. Falls back to fixed numeric
/// formats when the locale APIs fail.
pub fn short_time_and_date() -> (String, String) {
    use crate::bindings::SYSTEMTIME;
    windows_core::link!("kernel32.dll" "system" fn GetLocalTime(st: *mut SYSTEMTIME));
    windows_core::link!("kernel32.dll" "system" fn GetTimeFormatW(locale: u32, flags: u32, time: *const SYSTEMTIME, format: *const u16, out: *mut u16, size: i32) -> i32);
    windows_core::link!("kernel32.dll" "system" fn GetDateFormatW(locale: u32, flags: u32, date: *const SYSTEMTIME, format: *const u16, out: *mut u16, size: i32) -> i32);
    const LOCALE_USER_DEFAULT: u32 = 0x400;
    const TIME_NOSECONDS: u32 = 0x2;
    const DATE_SHORTDATE: u32 = 0x1;
    // SAFETY: plain FFI calls; the buffers are sized generously for any locale's
    // short formats and NUL-terminated by the APIs on success.
    unsafe {
        let mut st = SYSTEMTIME::default();
        GetLocalTime(&mut st);
        let mut tbuf = [0u16; 128];
        let tn = GetTimeFormatW(
            LOCALE_USER_DEFAULT,
            TIME_NOSECONDS,
            &st,
            core::ptr::null(),
            tbuf.as_mut_ptr(),
            tbuf.len() as i32,
        );
        let mut dbuf = [0u16; 128];
        let dn = GetDateFormatW(
            LOCALE_USER_DEFAULT,
            DATE_SHORTDATE,
            &st,
            core::ptr::null(),
            dbuf.as_mut_ptr(),
            dbuf.len() as i32,
        );
        let time = if tn > 1 {
            crate::wide::from_wide(&tbuf[..(tn - 1) as usize])
        } else {
            format!("{:02}:{:02}", st.wHour, st.wMinute)
        };
        let date = if dn > 1 {
            crate::wide::from_wide(&dbuf[..(dn - 1) as usize])
        } else {
            format!("{:02}/{:02}/{:04}", st.wDay, st.wMonth, st.wYear)
        };
        (time, date)
    }
}
