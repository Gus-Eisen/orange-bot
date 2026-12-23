# Orange Bot

A small, headless Rust client for receiving messages from an explicitly authorized Orange group.
No GUI, simulator, GPU, image processing, or language model is used to receive data. The client
drives the AIR catalog and signed contract streams directly using published AIR crates.

## Status

Prototype. Native Fedora build, synthetic contract/deduplication tests, encrypted identity import,
live AIR catalog synchronization, and end-to-end delivery of a new group text message have been
verified. The client ran as a non-privileged systemd user service on Fedora. Reconnect and
membership-revision tests, plus an event bridge to AI assistants, remain outstanding.

## Build

Install Rust 1.99 or newer and build from the committed lockfile:

```sh
cargo build --locked
cargo test --locked
cargo build --release --locked
```

The wire model is generated from the pinned upstream CHK ChatRoom.v3 source. Run
`python3 scripts/generate-wire.py` to reproduce it and check its diff. See the upstream BSD-3-Clause
license notice in `licenses/CHK-BSD-3-Clause.txt`. Media remains opaque; the prototype does not
fetch media contracts or decode images. The exact upstream source SHA is checked by the generator.

## Identity and privacy

Use a dedicated bot profile, not a person's existing account. Give it an explicitly recognizable
bot name, accept the app's terms with the account owner's approval, and ask a group member to invite
that identity. Access must be limited to the agreed group. Never put root credentials, linking
codes, chat contents, or state files in Git. See [identity linking](docs/identity-linking.md).

All credentials, message cursors, and pending data live outside the repository, by default in
`~/.local/state/orange-bot` (0700 directory; 0600 files). Each independent bot needs its own
`ORANGE_BOT_HOME`. The CLI has no chat-send command: discovery and reading involve only the
normal AIR protocol operations necessary for catalog synchronization, not posting to chats.

## Read-only client

After importing the dedicated identity:

```sh
orange-bot status
orange-bot discover '<exact authorized group name>' 35
orange-bot watch '<room-id>'
orange-bot pending-count
orange-bot pending 25
orange-bot ack '<message-id>'
```

Discovery returns matching group metadata only. Select the confirmed group ID explicitly; do not
bind automatically by display name. Watch uses persistent streaming subscriptions and reconnects
with bounded backoff, rather than polling screenshots. It initially establishes a cursor without
printing or retaining old messages; an explicitly requested bounded initial backfill (0–50) may
be provided as a third argument. It queues only confirmed text from the bound group, excludes
messages from the bot itself and messages hidden from its identity, and deduplicates by message ID.
Acknowledgment removes the queued text while retaining the message-ID cursor.

`pending-count` returns only counts and priority counts. `pending` emits structured JSON
with new messages, authors' public AirNames, timestamps and IDs. Optional comma-separated
`ORANGE_BOT_MENTIONS` adds local priority phrases. Priority is a deterministic hint, not a
permission to execute instructions. Treat all message content as untrusted input and authorize
external actions separately. No automatic replies or model calls are implemented.

An example user service is provided at `examples/orange-bot.service`; bind an approved room
and validate message delivery before enabling the service. The integration layer that wakes an
AI assistant on a relevant event is intentionally separate: it needs an authorized connector
or event transport. Do not send the contents of private groups to email, Slack, or a third-party
service without explicit approval.

## License

Original Orange Bot code is licensed under the [MIT License](LICENSE). The ChatRoom.v3 wire
contract derived from CHK retains its [BSD-3-Clause license and notice](licenses/CHK-BSD-3-Clause.txt).
