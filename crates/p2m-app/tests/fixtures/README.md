# PST test fixtures

`migration-sample.pst` is the public `javalibpst-dist-list.pst` sample used by
the JavaLibPST test suite (pypstreader fixture corpus, MIT/Apache-2.0). It
contains a small mailbox with an Inbox, Calendar (one appointment), Contacts
(one contact and one distribution list) and several empty folders. It contains
no private data. SHA-256:
`c86841da106036b5abe5a2141dc7644cbb2bf8b504873515eb35a2efeb8c28ac`.

`mail-sample.pst` is the public `pstsdk-sample2.pst` sample from the same corpus
(pypstreader, MIT/Apache-2.0). It contains one mail with a text body and a JPEG
attachment, and no private data. SHA-256:
`587a1ae2785eb218d7d42a98d43ded546aa72670908269d7b3ab25a711a91871`.

The headless GUI test copies `migration-sample.pst` to a temporary file, opens
it through the real `PstReader`, selects the folder tree, fills the target form
and builds the plan. `tests/migration_e2e.rs` runs both fixtures through the
real migration engine against local mock IMAP and DAV servers. Keeping the
fixtures in the repository makes those tests independent of the developer
machine.
