# Local patch to outlook-pst 1.2.0

This directory is the published `outlook-pst` 1.2.0 crate (MIT, Microsoft),
vendored so that the one fix below can be applied while keeping the public API
and the crate's Rust 1.82 MSRV.

## Fix: messages without a sub-node tree

Upstream `MessageInner::read_embedded` required `node.sub_node()` and returned
`MessagingError::MessageSubNodeTreeNotFound` when the node's `bidSub` was 0.
MS-PST 2.4.5.3 requires a recipient table, but Outlook writes messages without
a sub-node tree, for example calendar items that have no attendees and no
attachments. Those items are readable; the recipient and attachment tables are
simply absent.

The patch reads the property context first and, when `bidSub` is 0, uses an
empty sub-node map so the message opens with no recipient or attachment table.
It matches the fix in the maintained `pstsmith` fork
(<https://github.com/baozdemir/pstsmith>, `crates/pstsmith/src/messaging/message.rs`).

The regression test is in `crates/p2m-pst/src/reader.rs`
(`appointments_without_subnode_tree_are_readable`) with the fixture
`crates/p2m-app/tests/fixtures/appointments-no-subnode.pst`; the end-to-end
test is `migration_writes_appointments_without_subnode_tree` in
`crates/p2m-app/tests/migration_e2e.rs`.

The referenced `pstsmith` source is version 0.1.0, git commit
`cd027e87da33d8a13dfd73b2ec82bfca4221616d` (`crates/pstsmith/src/messaging/message.rs`,
`MessageInner::read_embedded`).

Remove this vendor directory and the `[patch.crates-io]` entry in the root
`Cargo.toml` once a released `outlook-pst` version contains the fix.
