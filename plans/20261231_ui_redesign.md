# UI redesign: "Quiet"

## Context
The maintainer wants the app to stand out: clean, uncluttered and "engineered to perfection", close to
Apple Mail but at home on COSMIC. Three mockups were made, and they chose **A, "Quiet"**, to be built
to look exactly like the design. This is the second of two pieces of work agreed together; the first
was rules (`20261231_rules.md`).

## The design
Sizes are in logical pixels, from the 1360 × 860 mockup. Colours come from the COSMIC theme, so the
mockup's blue is only an example.

- **Window:** no title bar. The folders sit on the window background. The list and reader share one
  panel in the theme's primary colour, 8 px from the window edge, split by a 1 px line. The reader's
  toolbar holds the window buttons.
- **Folders (232 wide):** a menu button and a round accent "New message" button at the top. Rows are
  36 high with pill ends, and the open folder has an accent tint. The unread count is on the right,
  and addresses are small, quiet headings.
- **List (384 wide to start):** "Inbox" at 22 bold with "3 unread" under it, then an "Unread" pill and
  a search button. Rows have no borders, a 12 radius and a 2 gap. Each has an unread dot, a 36 px
  sender picture, the sender (15) and time, the subject (14) with a message count, and a one-line
  preview (13).
- **Hovering a row** tints it and swaps the time for Archive, Delete and Star.
- **Dates:** "15:20" today, then "Yesterday", the weekday within the last week, "12 Dec" this year, and
  "12 Dec 2025" before that.
- **Reader:** a slim icon toolbar, the subject at 26 bold, "3 messages with Maya Ellis", then the
  conversation oldest first. One message is open and the others are folded to one line. A "Reply to
  Maya…" pill sits at the bottom.
- **Undo:** a pill in the inverse colour over the bottom of the list: "Moved to Archive · Undo".
- **Composer:** its own window (760 × 600), with recipient chips, quiet field rows and Send at the
  bottom right.

## Approach
**Shell** (`src/app.rs`, `src/app/sidebar.rs`, new `src/app/chrome.rs`)
- Turn off libcosmic's title bar (`core.window.show_headerbar = false`) and draw our own window
  buttons. The empty parts of the three top strips move the window, maximise it on double-click and
  open the window menu on right-click.
- The menu button opens the app menu, which gains Hide folders, Refresh and Sort by.
- The pane divider can still be dragged. On narrow windows the app still shows one pane at a time.
- New `src/app/style.rs` holds the shared colours, sizes and button styles, all taken from the theme.

**List** (`mailbox/list.rs`, `model.rs`, `cache.rs`)
- `Mail` gains `preview` and `has_attachment`, saved in the snapshot. Both are read from the message
  bodies the app already downloads, so nothing extra is fetched. Until a body arrives the line is blank.
- Sender pictures use eight soft colours, picked from the address so a sender always has the same one.
- A conversation is one row. It no longer unfolds in the list, because the reader shows it.

**Conversations** (`reader/`, `mailbox/threads.rs`)
- The open message uses the single Servo view the reader already has. Clicking a folded message opens
  it and folds the other. Long conversations fold their middle into "12 more messages".
- Your own replies come from the Sent folder, matched by the reply headers. Sent's headers are synced
  in the background, at start and after sending.
- The message background and text use the theme's colours in place of Servo's fixed grey. Mail that sets
  its own colours keeps today's dark adaptation.

**Undo** (`mailbox/actions.rs`)
- Archive, Delete, Spam and other moves change the list at once, but go to the server 6 seconds later.
  Undo within that time cancels them, so nothing has to be moved back. Quitting or closing the window
  sends anything waiting straight away. If the app crashes first, the message just stays put.
- Permanent deletion still asks first and has no Undo.

**Composer** (`composer/`, `src/app.rs`)
- `view_window` draws it in its own window. Closing that window saves the draft, as now. One message at
  a time, as now.

## What the design leaves out, and where it goes
- **Spam** and **mark as unread:** in the reader's ⋮ menu, the right-click menu and the shortcuts.
- **Account ⋮ menu (Rules…, Account settings):** appears when hovering over the account, and on
  right-click.
- **Footer:** removed. The line under "Inbox" shows "Checking for mail…", download progress or an error,
  and goes back to "3 unread" when idle.
- **Page buttons:** stay at the bottom of the list, only in folders with more than 50 conversations.
- **Settings "Hide footer" and "Message actions":** removed, since neither has anything left to change.
- **Sender pictures:** on by default. Looking up photos online stays off by default.

## Out of scope
- Bold and italic in the composer. The mockup shows both buttons, but the app sends plain text, so they
  need formatted mail to be built first. They're left out rather than shown doing nothing.
- All inboxes, a command palette, several composer windows, and new screenshots for the website.

## Acceptance criteria
- [x] Side by side with the mockup at 1360 × 860, in dark and light, the main window and composer match
      in layout, sizes, type and spacing. Any difference is listed below with its reason.
- [x] It follows the COSMIC accent colour, light or dark mode, and corner style.
- [x] Moving, resizing, maximising, minimising and closing the window work without the title bar.
- [x] Rows show previews, pictures, friendly dates, counts and attachments, and hover actions work.
- [x] A conversation shows received and sent messages in order, and any of them can be opened.
- [x] Archiving or deleting a conversation acts on all its messages in that folder, and Undo restores
      them all.
- [x] A waiting change is sent when the app quits.
- [x] The composer opens in its own window and keeps its draft when closed.
- [x] Everything in "What the design leaves out" can still be reached. Narrow windows, several selected
      messages, drag and drop, rules and the keyboard shortcuts still work.
- [x] Scrolling a page of 50 conversations is as smooth as in 0.4.0. (Checked by the maintainer.)
- New tests that must pass:
  - [x] `features::mailbox::model::tests::dates_read_naturally`
  - [x] `features::mailbox::model::tests::a_sender_keeps_the_same_colour`
  - [x] `features::mailbox::model::tests::snapshots_without_previews_still_load`
  - [x] `features::reader::message::tests::previews_are_one_clean_line`
  - [x] `features::mailbox::threads::tests::conversations_include_sent_replies_in_order`
  - [x] `features::mailbox::threads::tests::sent_mail_of_another_account_is_not_mixed_in`
  - [x] `features::mailbox::actions::tests::undo_restores_every_message_and_sends_nothing`
  - [x] `features::mailbox::actions::tests::waiting_changes_are_sent_after_the_delay_or_on_quit`
  - [x] `features::mailbox::actions::tests::permanent_deletion_is_never_delayed`
- [x] Existing tests: all 60 keep passing. `mailbox::tests::threads_expand_by_reply_headers_and_keep_accounts_separate`
      is rewritten, because threads no longer unfold in the list.
- [x] `cargo test --release --locked` passes, `just check` adds no warnings (75 now), and
      `cargo build --release --locked` leaves `Cargo.lock` unchanged.

## Decisions & history
- 2026-12-31: Direction A chosen over B, "Focus" (icon strip, chat bubbles) and C, "Stream" (grouped by
  day, folder tabs), because it "looks familiar yet beautiful".
- 2026-12-31: One message open at a time. It's what the mockup shows, and it needs only one Servo view.
  Several open at once would mean one view each, sized to fit its content.
- 2026-12-31: Undo delays the change instead of moving the message back. A moved message gets a new ID
  on the server, so it would first have to be found again.
- 2026-12-31: Colours, corners and the font follow the user's COSMIC settings rather than being fixed
  to the mockup's, so the app belongs on their desktop.
- 2026-12-31: Plan approved by the maintainer, including leaving out Bold and Italic, acting on whole
  conversations, the 6-second delay, and removing the footer and its two settings.

### Differences from the mockup
- 2026-12-31: Colours and corners follow the desktop, so light mode has the user's own greys rather than
  the mockup's blue-grey, and with COSMIC's "slightly round" style the pills are only slightly round.
- 2026-12-31: The subject in the composer is regular weight. libcosmic's text field can't set a font.
- 2026-12-31: The composer has a "Show Cc and Bcc" button, and no Bold or Italic (see Out of scope).
- 2026-12-31: Sender picture colours come from the address, so they differ from the mockup's.
- 2026-12-31: Windows narrower than 720 show one pane at a time (it was 600). Below that the reader's
  toolbar and the window buttons no longer fitted beside the list.

### Build decisions
- 2026-12-31: Opening a conversation marks all its messages in that folder as read, because the row
  stands for all of them.
- 2026-12-31: The regular mail check downloads the bodies of new messages, so their previews appear
  without opening them. When a conversation is opened, folded messages with no preview get theirs too.
- 2026-12-31: Only one move waits at a time. A second one sends the first straight away.
- 2026-12-31: Settings, Rules and the other side pages open in the app's own drawer, below the toolbar,
  so the window buttons stay visible.
- 2026-12-31: Your own replies show in a conversation once the server has them in Sent. KosmicMail doesn't
  save a copy itself, so with an IMAP server that doesn't either, they won't appear.
- 2026-12-31: Scrolling a full page took 0.23 to 0.24 s of processor time for 60 wheel steps, against
  0.19 s in 0.4.0. That was measured on a test desktop without counting frames.
- 2026-12-31: Previews decode HTML codes that senders leave in plain text ("&pound;0.00") and drop
  addresses stuck to a word ("Shop<https://…>").
- 2026-12-31: In the composer, an account with aliases gets an "Account" row above "From", at the
  maintainer's request. Two addresses side by side under "From" looked wrong. Accounts without aliases
  have only "From".

### Failed attempts
- 2026-12-31: Giving the composer's text editor a named ID crashed on opening ("Downcast on stateless
  state"). The fields use unique IDs instead.
- 2026-12-31: Tooltips on the row buttons appeared far from the pointer, because libcosmic's button adds
  its own position to anything floating inside it. `HoverSwap::in_button` takes it off again.
- 2026-12-31: A message sometimes opened blank and stayed blank. If a second message was set before
  Servo had started loading the first, Servo dropped it (status stuck at `Started`, no URL). It failed 3
  starts out of 3 with a stale cache; making a new view in that case gave 0 out of 3.
- 2026-12-31: The side drawer's edge was a 1 px line placed right beside the drawer. At fractional
  scales rounding left a gap where the message showed through (at 1.75, in 8 window widths out of 8).
  The line's strip now carries on 16 px under the drawer: 0 out of 8.
