# PST test fixture

`migration-sample.pst` is the public `javalibpst-dist-list.pst` sample used by
the JavaLibPST test suite. It contains a small mailbox with an Inbox, Calendar
(one appointment), Contacts (one contact and one distribution list) and several
empty folders. It contains no private data.

The headless GUI test copies these bytes to a temporary file, opens it through
the real `PstReader`, selects the folder tree, fills the target form and builds
the plan. Keeping the fixture in the repository makes that test independent of
the developer machine.
