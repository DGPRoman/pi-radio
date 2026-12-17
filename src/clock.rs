//! Local wall-clock time, in the system time zone (`timedatectl`).

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LocalTime {
    pub hour: u8,
    pub min: u8,
    pub sec: u8,
    /// 0 = Sunday
    pub wday: u8,
    pub mday: u8,
    /// 0 = January
    pub mon: u8,
}

pub fn now() -> LocalTime {
    // SAFETY: localtime_r only writes the tm we pass; a zeroed tm is valid.
    let tm = unsafe {
        let t = libc::time(std::ptr::null_mut());
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&t, &mut tm);
        tm
    };
    LocalTime {
        hour: tm.tm_hour as u8,
        min: tm.tm_min as u8,
        sec: tm.tm_sec as u8,
        wday: tm.tm_wday as u8,
        mday: tm.tm_mday as u8,
        mon: tm.tm_mon as u8,
    }
}

impl LocalTime {
    /// "Thu, 17 Dec"
    pub fn date(&self) -> String {
        const D: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
        const M: [&str; 12] = [
            "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
        ];
        format!(
            "{}, {} {}",
            D[usize::from(self.wday) % 7],
            self.mday,
            M[usize::from(self.mon) % 12]
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_date() {
        let t = LocalTime {
            wday: 4,
            mday: 17,
            mon: 11,
            ..Default::default()
        };
        assert_eq!(t.date(), "Thu, 17 Dec");
    }

    #[test]
    fn now_is_sane() {
        let t = now();
        assert!(t.hour < 24 && t.min < 60 && (1..=31).contains(&t.mday));
    }
}
