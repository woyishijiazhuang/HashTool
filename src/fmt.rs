use std::time::SystemTime;
use windows_sys::Win32::Foundation::{FILETIME, SYSTEMTIME};
use windows_sys::Win32::Storage::FileSystem::FileTimeToLocalFileTime;
use windows_sys::Win32::System::Time::FileTimeToSystemTime;

/// 把整数部分每三位插入逗号（不依赖系统区域设置，保证结果稳定）。
pub fn group_digits(digits: &str) -> String {
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    let n = digits.len();
    for (i, ch) in digits.chars().enumerate() {
        if i > 0 && (n - i) % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out
}

/// 等价于 .NET 的 double.ToString("N0") / ("N1") / ("N2")（千分位逗号）。
pub fn group_decimal(value: f64, decimals: usize) -> String {
    let s = format!("{:.*}", decimals, value);
    let (int_part, frac) = match s.split_once('.') {
        Some((a, b)) => (a, Some(b)),
        None => (s.as_str(), None),
    };
    let (neg, digits) = match int_part.strip_prefix('-') {
        Some(d) => (true, d),
        None => (false, int_part),
    };
    let mut out = String::new();
    if neg {
        out.push('-');
    }
    out.push_str(&group_digits(digits));
    if let Some(f) = frac {
        out.push('.');
        out.push_str(f);
    }
    out
}

pub fn group_u64(value: u64) -> String {
    group_digits(&value.to_string())
}

pub fn format_size(bytes: u64) -> String {
    if bytes >= 1_073_741_824 {
        format!("{} GB", group_decimal(bytes as f64 / 1_073_741_824.0, 2))
    } else if bytes >= 1_048_576 {
        format!("{} MB", group_decimal(bytes as f64 / 1_048_576.0, 2))
    } else if bytes >= 1024 {
        format!("{} KB", group_decimal(bytes as f64 / 1024.0, 1))
    } else {
        format!("{} B", bytes)
    }
}

pub fn format_mb_per_sec(bytes: u64, seconds: f64) -> String {
    if seconds <= 0.0 {
        return "0 MB/s".to_string();
    }
    group_decimal(bytes as f64 / 1_048_576.0 / seconds, 0) + " MB/s"
}

pub fn format_seconds(seconds: f64) -> String {
    format!("{:.2}", seconds)
}

pub fn format_local_time(t: SystemTime) -> String {
    let dur = match t.duration_since(SystemTime::UNIX_EPOCH) {
        Ok(d) => d,
        Err(_) => return "-".to_string(),
    };
    let ticks = (dur.as_secs() + 11_644_473_600) * 10_000_000 + (dur.subsec_nanos() as u64) / 100;
    let ft = FILETIME {
        dwLowDateTime: ticks as u32,
        dwHighDateTime: (ticks >> 32) as u32,
    };
    unsafe {
        let mut local = FILETIME {
            dwLowDateTime: 0,
            dwHighDateTime: 0,
        };
        let mut st: SYSTEMTIME = std::mem::zeroed();
        if FileTimeToLocalFileTime(&ft, &mut local) == 0 {
            return "-".to_string();
        }
        if FileTimeToSystemTime(&local, &mut st) == 0 {
            return "-".to_string();
        }
        format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02}",
            st.wYear, st.wMonth, st.wDay, st.wHour, st.wMinute, st.wSecond
        )
    }
}

pub fn hex(bytes: &[u8]) -> String {
    const TABLE: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(TABLE[(b >> 4) as usize] as char);
        out.push(TABLE[(b & 0x0f) as usize] as char);
    }
    out
}
