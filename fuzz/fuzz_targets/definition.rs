#![no_main]

libfuzzer_sys::fuzz_target!(|data: &[u8]| dredgr_fuzz::definition::check(data));
