#![no_main]

libfuzzer_sys::fuzz_target!(|data: &[u8]| dredgr_fuzz::json::check(data));
