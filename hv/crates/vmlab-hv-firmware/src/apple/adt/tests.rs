//! The ADT builder against our own reader (phase asahi V2) and against the
//! bytes of the format as m1n1 v1.9.9 reads it.

use super::*;

#[test]
fn a_node_is_its_counts_then_padded_properties_then_children() {
    let tree = Node::new("device-tree")
        .u32("#size-cells", 2)
        .with(Node::new("chosen"));
    let bytes = encode(&tree).unwrap();
    // The root: two properties, one child.
    assert_eq!(&bytes[..8], &[2, 0, 0, 0, 1, 0, 0, 0]);
    // `name`, 12 bytes with the NUL: no padding.
    assert_eq!(&bytes[8..12], b"name");
    assert!(bytes[12..40].iter().all(|byte| *byte == 0));
    assert_eq!(&bytes[40..44], &12u32.to_le_bytes());
    assert_eq!(&bytes[44..56], b"device-tree\0");
    // `#size-cells`, 4 bytes.
    assert_eq!(&bytes[56..67], b"#size-cells");
    assert_eq!(&bytes[88..92], &4u32.to_le_bytes());
    assert_eq!(&bytes[92..96], &2u32.to_le_bytes());
    // The child: one property, no children; `chosen` and its NUL is 7
    // bytes, padded to 8.
    assert_eq!(&bytes[96..104], &[1, 0, 0, 0, 0, 0, 0, 0]);
    assert_eq!(&bytes[136..140], &7u32.to_le_bytes());
    assert_eq!(&bytes[140..148], b"chosen\0\0");
    assert_eq!(bytes.len(), 148);
}

#[test]
fn what_the_builder_writes_the_reader_reads_back() {
    let tree = Node::new("device-tree")
        .string("model", "test")
        .u64("dram-base", 0x8_0000_0000)
        .with(
            Node::new("arm-io")
                .u32("#address-cells", 2)
                .cells("ranges", &[0, 0, 0, 2, 0, 6])
                .with(Node::new("uart0").cells("reg", &[0x3520_0000, 0, 0x4000, 0])),
        )
        .with(Node::new("chosen").bytes("empty", &[]));
    let back = decode(&encode(&tree).unwrap()).unwrap();
    assert_eq!(back, tree);
    assert_eq!(back.at("/arm-io/uart0").and_then(Node::name), Some("uart0"));
    assert_eq!(back.at("chosen").unwrap().property("empty"), Some(&[][..]));
    assert!(back.at("/arm-io/uart1").is_none());
}

#[test]
fn the_builder_refuses_what_m1n1_would_not_read() {
    let long = "a".repeat(32);
    assert!(encode(&Node::new("x").u32(&long, 0)).is_err());
    assert!(encode(&Node::new("x").bytes("big", &vec![0; MAX_VALUE + 1])).is_err());
    let mut deep = Node::new("leaf");
    for _ in 0..MAX_DEPTH {
        deep = Node::new("n").with(deep);
    }
    assert!(encode(&deep).is_err());
    let none = Node {
        properties: Vec::new(),
        children: Vec::new(),
    };
    assert!(encode(&none).is_err());
}

#[test]
fn the_reader_refuses_a_cut_tree_and_a_bad_size() {
    let bytes = encode(&Node::new("device-tree").u32("x", 1)).unwrap();
    assert!(decode(&bytes[..bytes.len() - 4]).is_err());
    let mut longer = bytes.clone();
    longer.extend([0; 4]);
    assert!(decode(&longer).is_err());
    let mut bad = bytes;
    // The size of `x`, with a bit that m1n1 refuses.
    let at = 8 + 32 + 4 + 12 + 32;
    bad[at..at + 4].copy_from_slice(&0x0010_0004u32.to_le_bytes());
    assert!(decode(&bad).is_err());
}

/// A made-up tree in the form of a user's tree file (macos-m1 F1): two
/// properties of `/chosen` and one of `/cpus/cpu0` with the template flag.
fn foreign() -> Foreign {
    Foreign {
        root: Node::new("device-tree")
            .string("target-type", "J274")
            .with(
                Node::new("chosen")
                    .u64("dram-size", 0)
                    .u32("chip-id", 0x8103)
                    .bytes("random-seed", &[0; 16]),
            )
            .with(Node::new("cpus").with(Node::new("cpu0").string("state", "")))
            .with(Node::new("vmlab")),
        templates: vec![
            ("/chosen".into(), "dram-size".into()),
            ("/chosen".into(), "random-seed".into()),
            ("/cpus/cpu0".into(), "state".into()),
        ],
    }
}

#[test]
fn the_foreign_reader_keeps_the_template_flag_apart() {
    let tree = foreign();
    let bytes = encode_foreign(&tree).unwrap();
    // The size of `dram-size` carries bit 31 in the file. The root is its
    // counts, `name` (36 and 12 bytes) and `target-type` (36 and 8); `/chosen`
    // is its counts and `name` (36 and 8), then `dram-size`'s name field.
    let chosen = 8 + 36 + 12 + 36 + 8;
    let size_at = chosen + 8 + 36 + 8 + 32;
    assert_eq!(&bytes[size_at - 32..size_at - 23], b"dram-size");
    assert_eq!(
        u32::from_le_bytes(bytes[size_at..size_at + 4].try_into().unwrap()),
        8 | TEMPLATE
    );
    let back = decode_foreign(&bytes).unwrap();
    assert_eq!(back, tree);
    assert!(back.is_template("/chosen", "random-seed"));
    assert!(back.is_template("/cpus/cpu0", "state"));
    assert!(!back.is_template("/chosen", "chip-id"));
    assert!(!back.is_template("/", "target-type"));
    // Our own reader drops the flag and reads the same nodes.
    assert_eq!(decode(&bytes).unwrap(), tree.root);
    // Our own writer writes no flag.
    let plain = decode_foreign(&encode(&tree.root).unwrap()).unwrap();
    assert!(plain.templates.is_empty());
}

#[test]
fn the_foreign_reader_takes_zeros_after_the_tree_and_nothing_else() {
    let mut bytes = encode_foreign(&foreign()).unwrap();
    bytes.extend([0; 0x40]);
    assert_eq!(decode_foreign(&bytes).unwrap(), foreign());
    assert!(decode(&bytes).is_err());
    bytes.push(1);
    let error = decode_foreign(&bytes).unwrap_err();
    assert!(error.contains("more than zeros"), "{error}");
    let cut = encode_foreign(&foreign()).unwrap();
    assert!(decode_foreign(&cut[..cut.len() - 4]).is_err());
}

#[test]
fn a_node_is_found_and_changed_by_its_path() {
    let mut tree = foreign().root;
    let cpu = tree.at_mut("/cpus/cpu0").unwrap();
    cpu.set("state", b"running\0".to_vec());
    cpu.set("cpu-id", vec![0; 4]);
    let cpu = tree.at("cpus/cpu0").unwrap();
    assert_eq!(cpu.property("state"), Some(&b"running\0"[..]));
    // A new property goes after the others; a known one stays in place.
    assert_eq!(cpu.properties[1].0, "state");
    assert_eq!(cpu.properties[2].0, "cpu-id");
    assert!(tree.at_mut("/cpus/cpu1").is_none());
}

#[test]
fn a_tree_cut_inside_the_padding_of_its_last_property_is_refused() {
    // `chosen` and its NUL is 7 bytes, padded to 8: cut the padding.
    let bytes = encode(&Node::new("chosen")).unwrap();
    let error = decode_foreign(&bytes[..bytes.len() - 1]).unwrap_err();
    assert!(error.contains("padding"), "{error}");
    assert!(decode(&bytes[..bytes.len() - 1]).is_err());
}
