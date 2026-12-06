pub fn write_leaves_reserve(free: u64, write: u64, reserve: u64) -> bool {
    let remaining = free.saturating_sub(write);
    write <= free && remaining >= reserve
}
