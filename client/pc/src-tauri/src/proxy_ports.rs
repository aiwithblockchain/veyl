//! 代理模式的端口：mixed 入站与 Clash 控制口。
//!
//! mixed 用固定小段（17890–17899），与主客户端的 7890–7899 错开；
//! Clash 控制口沿用随机段，但要真的试探一次占用。

use std::ops::RangeInclusive;

pub const MIXED_PORT_RANGE: RangeInclusive<u16> = 17890..=17899;
const CLASH_PORT_RANGE: RangeInclusive<u16> = 15_000..=25_000;

/// 在该段里找一个能绑上的端口。`None` 表示这一段都被占了。
pub fn free_port_in(range: RangeInclusive<u16>) -> Option<u16> {
    range.into_iter().find(|port| can_bind(*port))
}

pub fn mixed_port() -> Option<u16> {
    free_port_in(MIXED_PORT_RANGE)
}

/// Clash 控制口：随机起点、线性试探，跳过 mixed 段。
pub fn clash_port() -> Option<u16> {
    use rand::Rng;
    let span = u32::from(CLASH_PORT_RANGE.end() - CLASH_PORT_RANGE.start() + 1);
    let start = rand::thread_rng().gen_range(0..span);
    (0..span)
        .map(|offset| {
            let port = (start + offset) % span;
            CLASH_PORT_RANGE.start() + port as u16
        })
        .find(|port| !MIXED_PORT_RANGE.contains(port) && can_bind(*port))
}

fn can_bind(port: u16) -> bool {
    std::net::TcpListener::bind(("127.0.0.1", port)).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_free_port_can_actually_be_bound() {
        let port = free_port_in(17890..=17899).expect("本机 17890 段至少应有一个空闲端口");
        assert!((17890..=17899).contains(&port));
    }

    #[test]
    fn a_port_already_in_use_is_skipped() {
        let held = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let taken = held.local_addr().unwrap().port();
        assert_eq!(free_port_in(taken..=taken), None);
    }

    #[test]
    fn the_clash_port_avoids_the_mixed_range() {
        let port = clash_port().expect("Clash 段应有空闲端口");
        assert!(!MIXED_PORT_RANGE.contains(&port));
        assert!((15_000..=25_000).contains(&port));
    }
}
