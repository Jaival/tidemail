---
title: Tidemail privacy policy
---

# Tidemail privacy policy

Last updated: 2026-12-19

Tidemail is a Gmail client that runs on your Windows PC. It has no server of its own. The
developer does not receive your mail, your account details or any usage data. Tidemail has no
telemetry.

## What Tidemail can access

When you sign in, Google asks you to grant the `gmail.modify` permission. Tidemail uses it to
read, search, organise, draft and send mail when you use those features. Sync runs in the
background while Tidemail is running. Tidemail does not use your mail for advertising or to
train AI models, and does not sell it.

## What is stored on your PC

- Mail, drafts, the search index, settings, attachments and an error log are stored in
  `%LOCALAPPDATA%\Tidemail`. Tidemail does not encrypt these files itself.
- The mail viewer (Microsoft Edge WebView2) keeps its data in the `WebView2` folder there.
- The Google sign-in token is stored in Windows Credential Manager.
- New-mail notifications (on by default) show the sender and subject; Windows keeps them in
  its notification center until you clear them. Turn them off in Tidemail (Ctrl+K, "New mail
  notifications").

Attachments you save or open elsewhere, and text you copy, leave Tidemail's control.

## What leaves your PC

- **Google.** Tidemail connects to Google to sign in, sync, and save and send your mail. Google
  handles this data under its own privacy policy.
- **Remote images.** They are blocked by default. If you allow them for a sender, they load from
  the servers named in the mail. Those servers can see your IP address and that you opened the
  mail.
- **Links.** Links you click open in your browser.
- **Microsoft WebView2** is a Microsoft component. Microsoft may process data about its use under
  the Microsoft privacy statement.

Mail you send goes to the recipients you choose. Apart from these cases, Tidemail does not send
your data to anyone.

## How to delete your data

1. In Tidemail, open the command palette (Ctrl+K), choose "Sign out" for each account, then
   "Sign out and delete the mail on this PC". This deletes that account's mail, drafts and unsent
   messages from the local database, the attachments Tidemail downloaded for it, and its sign-in
   token. Copies you moved or saved elsewhere are not deleted. Mail in Gmail is not deleted.
   ("Sign out, keep the mail on this PC" deletes only the sign-in token; the mail stays readable.)
   Both choices also end Tidemail's access at Google, on all your PCs.
2. Quit Tidemail, then delete the folder `%LOCALAPPDATA%\Tidemail`. This deletes the remaining
   local files, for all accounts.
3. If you signed out without an internet connection, Tidemail says that Google may still list it.
   Remove it from the third-party connections of your Google Account:
   <https://myaccount.google.com/connections>.

## Google user data

Tidemail's use and transfer of information received from Google APIs adheres to the
[Google API Services User Data Policy](https://developers.google.com/terms/api-services-user-data-policy),
including the Limited Use requirements.

## Changes and contact

Changes to this policy are published on this page with a new date.

Contact: open an issue at <https://github.com/Jaival/tidemail/issues>.
