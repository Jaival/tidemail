# 0005: Projects and inbox groups

Date: 2026-12-13. Status: accepted. Decided in the Phase 4 grilling session.

## Context

SPEC feature 9 asked for projects (user-defined groups of threads) and
automatic classification. Two problems: mail about one topic is spread over
threads and senders, and the inbox mixes mail from people with noise.

Counted on a copy of the user's mailbox (2026-12-13, totals only; 1 account,
194 days, 8,418 received threads, all still in the inbox):

| Gmail category | Messages | Per day, last 30 days | Read |
|---|---|---|---|
| Personal | 255 | 1.6 | 100 % |
| Updates | 6,361 | 41 | 40 % |
| Promotions | 1,944 | 13 | 19 % |
| Social, Forums | 85 | | |

- Every message has exactly one category.
- Personal is a clean group. Updates is 74 % of the mail and is mixed: 4 of the
  15 received threads the user answered are only in Updates.
- Sender rules fit: 20 of 520 senders make 61 % of Updates. Of 325 senders with
  3 or more messages, 16 are in both Personal and another category.
- Two of 22 user labels hold nearly all labelled mail (1,077 and 259 messages).

Facts about Gmail: `gmail.modify` allows `labels.create`, `patch` and `delete`
(5 units for create and delete). New messages do not inherit a label from their
thread. `labelListVisibility` hides a label in Gmail's list. A mailbox holds at
most 10,000 labels.

## Decision

### Inbox groups

- The inbox has three groups, shown as tabs: **Main**, **Updates**, **Bulk**
  (Promotions, Social, Forums). The app starts on Main. `1` `2` `3` switch. The
  tabs also show in the inbox of one account. Search covers all groups.
- A received message gets its group from the first rule that matches:
  1. the user's choice for the sender,
  2. the user's choice for the sender's domain,
  3. Main, when the user has written to the sender before,
  4. Gmail's category (Personal or none: Main).
- A thread is in Main when it is starred or the user wrote in it. Otherwise it
  takes the highest group of its received messages: Main, Updates, Bulk.
- A project does **not** bring a thread to Main: one busy project would fill it.
- `t` opens a picker that sets the group for the sender, or for the whole domain
  (exactly: `@mail.x.io` is not `@x.io`),
  for stored and new mail. Public domains (gmail.com, …) get no domain choice.
  Ctrl+Z undoes it, "Automatic" in the picker clears it.
- The Inbox number in the navigation counts Main only. Updates and Bulk show
  muted numbers on their tabs. Only Main mail gives a Windows notification.
- "Archive all" archives every thread of a view. Its confirmation shows the
  numbers and offers "Older than 30 days" (first) and "All". It can be undone.
  Like `e`, it archives in Gmail too, through the action queue; it deletes nothing.
  It works in the three inbox groups and leaves starred threads alone (2026-12-14).
- Equal label changes go to Gmail together (`messages.batchModify`, up to 1,000
  messages). That call takes message ids, and mail older than the sync window is
  not stored, so a thread that may have such mail still goes alone with
  `threads.modify`: else its old messages would keep it in Gmail's inbox.
- The navigation gets an "Archive" list: received mail that is not in the inbox,
  Trash or Spam. Without it, archived mail is only reachable by search and labels.
  Like the groups, it is one more `thread_labels` key (`ARCHIVE`).

### Projects

- A project is a named group of threads for one topic **that can end**. A label
  stays a permanent tag.
- A project **is** the Gmail label `Projects/<name>`, with the same name in each
  account it uses. The name joins the accounts. A label made under `Projects/`
  in Gmail is a project too. Tidemail creates the label in an account when the
  first thread there needs it, also offline (through the action queue).
- A thread is in zero or one project. If Gmail puts it in two, Tidemail shows it
  in both and does not repair it.
- Putting a thread in a project does not archive it.
- **End:** the project leaves the navigation and the picker, its rules stop, its
  threads keep the label. Stored as `labelListVisibility = labelHide`, so Gmail
  hides it too and the state survives a lost database. Ctrl+K opens it again. A
  new reply does not.
- **Delete** removes the label, never mail. It asks first, with the number of
  threads. **Rename** to a name that exists is refused. When one account cannot
  rename, the others get the old name back, so the project stays one project.
- An existing label can become a project: it is renamed, so its mail and Gmail
  filters stay.
- The project view is the normal thread list. No notes, tasks, dates or files.
- Tide: a PROJECTS section above LABELS, with unread counts. Command: a Projects
  entry that opens the picker. `p` puts the thread in a project, a new name
  creates one. `g p` goes to a project. Thread rows show the project's name as a
  text tag without a colour of its own (colour marks the account).

### Project rules and suggestions

- A rule sends a sender or a domain to a project. Only a rule the user confirmed
  acts without asking. A sender rule wins over a domain rule. A rule never moves
  a thread that is already in a project.
- Rules act on mail that arrives after the last sync, also when Gmail's history
  has expired (decided 2026-12-19). Old mail from a backfill is not sorted.
- After a thread is put in a project, the toast offers "Always for this sender".
  Accepting also adds the sender's stored threads, after showing their number.
- A suggestion ("Add to <project>?" in the reader header) appears when the sender
  or a non-public domain is already in an active project but has no rule. `p`
  `Enter` accepts. × stops that suggestion for that sender.
- No text comparison in the first version.

### Privacy and storage

- Mail text never leaves the PC for classification. No AI model.
- Group choices and rules are stored only in the local database. Gmail's
  categories are not changed. A lost database loses the rules, not the projects.

### How

- `recompute_thread` computes the group and writes it as one more
  `thread_labels` key (`INBOX/main`, `INBOX/updates`, `INBOX/bulk`) beside
  `INBOX`. The list query, paging, unread counts and change notices work
  unchanged, and each tab is one index range scan.

## Alternatives

- **Two groups (Main, Other):** 98 % of threads would be in Other, with adverts
  next to mail the user answers.
- **Four types (person, newsletter, receipt, notification):** more logic, and
  nothing different to do with each type.
- **Projects only in the local database:** not visible on the phone, and lost
  with the database.
- **Rules as Gmail filters:** needs the scope `gmail.settings.basic` and a new
  sign-in.
- **Cloud AI classification:** mail text would leave the PC. Look at it again
  only if the local result is too weak.

## Build slices

Each is usable alone.

1. Groups: computation, tabs, `1` `2` `3`, `t`, numbers, notifications.
2. Archive all in a view, and the Archive list.
3. Labels in sync: create, rename, delete, hide; remove labels deleted in Gmail
   (today they stay in the sidebar).
4. Projects: navigation, `p`, `g p`, end, delete, label to project, row tag.
5. Project rules and suggestions.

Slice 1 goes first: the counts show that noise is the bigger problem, and it
needs nothing from the others.
