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
