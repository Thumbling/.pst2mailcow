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

`appointments-no-subnode.pst` is synthetic and contains seven
`IPM.Appointment` items ("Pfingstsonntag", ten days apart) in the Inbox,
without recipients or attachments. It was written with pstsmith 0.1.0
(commit `cd027e87da33d8a13dfd73b2ec82bfca4221616d`) and the `bidSub` of all
seven message nodes was then set to 0 to reproduce Outlook calendar items that
have no sub-node tree. The NBT leaf pages were found by their `nid` values
(`0x200004`, `0x200024`, …, `0x2000c4`); for the first node the generator kept
two leaf copies, so both were changed. The page CRC over the first 496 bytes
was recomputed and written at offset 500 of each 512-byte page. It contains no
private data. SHA-256:
`7d087d11d9daaae1c98410beccdb0d1a76148afb149b6cc26ccc8f46788609e6`.

The headless GUI test copies `migration-sample.pst` to a temporary file, opens
it through the real `PstReader`, selects the folder tree, fills the target form
and builds the plan. `tests/migration_e2e.rs` runs both fixtures through the
real migration engine against local mock IMAP and DAV servers. Keeping the
fixtures in the repository makes those tests independent of the developer
machine.
