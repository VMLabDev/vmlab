#![no_main]
use libfuzzer_sys::fuzz_target;
use vmlab_agent_proto::{app, fileops, watch};

fn check<D: Default, R: std::fmt::Debug + Eq>(
    data: &[u8],
    push: fn(&mut D, &[u8]),
    next: fn(&mut D) -> Result<Option<R>, String>,
    encode: fn(&R) -> Vec<u8>,
) {
    let mut decoder = D::default();
    // Split the first length prefix, then allow multiple records per chunk.
    let (prefix, rest) = data.split_at(data.len().min(3));
    for chunk in std::iter::once(prefix).chain(rest.chunks(127)) {
        push(&mut decoder, chunk);
        loop {
            let record = match next(&mut decoder) {
                Ok(Some(record)) => record,
                Ok(None) => break,
                Err(_) => return, // A malformed record ends this channel.
            };
            let mut roundtrip = D::default();
            push(&mut roundtrip, &encode(&record));
            assert_eq!(next(&mut roundtrip), Ok(Some(record)));
            assert_eq!(next(&mut roundtrip), Ok(None));
        }
    }
}

fuzz_target!(|data: &[u8]| {
    check(
        data,
        fileops::RecordDecoder::push,
        fileops::RecordDecoder::next_record::<fileops::Response>,
        |(response, payload)| fileops::encode_record(response, payload),
    );
    check(
        data,
        watch::RecordDecoder::push,
        watch::RecordDecoder::next_record,
        watch::encode_record,
    );
    check(
        data,
        app::RecordDecoder::push,
        app::RecordDecoder::next_record,
        app::encode_record,
    );
});
