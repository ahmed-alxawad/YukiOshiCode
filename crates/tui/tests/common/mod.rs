//! The largest golden files are kept gzipped, which holds the crate small
//! without leaving any case out. The `make.ts` scripts write them that way.

use std::io::Read;

pub fn unpack(packed: &[u8]) -> String {
    let mut text = String::new();
    flate2::read::GzDecoder::new(packed).read_to_string(&mut text).expect("golden unpacks");
    text
}
