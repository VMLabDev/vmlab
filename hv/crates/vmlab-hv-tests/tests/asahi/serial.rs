/// Reject ARM64 Linux backtraces in the guest UART transcript. A leading
/// printk timestamp is optional. There are currently no allow-listed traces.
pub fn assert_no_call_traces(serial: &str) {
    let traces: Vec<_> = serial
        .lines()
        .filter(|line| {
            let line = line.trim();
            let line = line.strip_suffix("\x1b[0m").unwrap_or(line);
            let line = line
                .strip_prefix("\x1b[")
                .and_then(|line| line.split_once('m'))
                .filter(|(style, _)| style.bytes().all(|b| b.is_ascii_digit() || b == b';'))
                .map_or(line, |(_, message)| message);
            let message = line
                .strip_prefix('[')
                .and_then(|line| line.split_once(']'))
                .filter(|(stamp, _)| {
                    stamp.trim().split_once('.').is_some_and(|(secs, micros)| {
                        !secs.is_empty()
                            && !micros.is_empty()
                            && secs
                                .bytes()
                                .chain(micros.bytes())
                                .all(|b| b.is_ascii_digit())
                    })
                })
                .map_or(line, |(_, message)| message.trim_start());
            message == "Call trace:"
                || message
                    .strip_prefix("Call trace (")
                    .is_some_and(|suffix| suffix.ends_with("):"))
        })
        .collect();
    assert!(
        traces.is_empty(),
        "guest kernel call traces: {traces:?}\n== serial ==\n{serial}"
    );
}
