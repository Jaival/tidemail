# Set up the Google sign-in

Tidemail connects your PC directly to Gmail. Google only allows this for a registered app, called an
"OAuth client", so you make your own. It is free, takes about 10 minutes, and you do it once.
Tidemail has no server that sees your mail.

You get two values, a **client ID** and a **client secret**, and put them in a file on your PC.

## Which type do you need?

Google asks who will use the client ("Audience"). Choose before you start:

| | **Personal** | **External** |
|---|---|---|
| Gmail accounts in Tidemail | One: the account that makes the client | Several |
| Warning at sign-in | No | "Google hasn't verified this app" |
| Extra work | None | A home page and a privacy policy link |

Take **Personal** if you use one Gmail account. You cannot change Personal to External later, or the
other way round; you would make a new project.

If Google does not show you Personal, use External.

## 1. Make a project

1. Open the [Google Cloud console](https://console.cloud.google.com/). For **Personal**, sign in with the
   Gmail account that you want to use in Tidemail.
2. Create a new project, for example `tidemail`, and make sure it is selected at the top of the page.
3. Go to **APIs & Services > Library**, search for **Gmail API** and click **Enable**.

## 2. Describe the app

1. Go to **Google Auth Platform > Branding** and click **Get started**.
2. App name: `Tidemail`. Support email: your address.
3. Audience: **Personal** or **External** (see above).
4. Contact email: your address. Accept the policy and click **Create**.
5. Go to **Data Access > Add or remove scopes**. Add this scope and save:

   ```text
   https://www.googleapis.com/auth/gmail.modify
   ```

   It lets Tidemail read, sort, draft and send your mail. It does not let it delete mail for good.

### Only for External

1. In **Branding**, fill in a home page and a privacy policy link, and add their domain under
   **Authorized domains**. Google requires these for a published app. Use pages of your own; a free
   GitHub Pages site is enough.
2. Go to **Audience** and click **Publish app**, so that the status is **In production**. Do not leave it
   in **Testing**: Google then ends your sign-in after 7 days.

You do not need to send the app to Google for verification. Without it, Google shows a warning at
sign-in and allows at most 100 users.

## 3. Make the client

1. Go to **Clients** and click **Create client**.
2. Application type: **Desktop app**. Name: `Tidemail`. Click **Create**.
3. Copy the client ID and the client secret now. Google shows the full secret only once. If you lose it,
   add a new secret to the client.

## 4. Give the values to Tidemail

1. Start Tidemail once, so that its folder exists.
2. Press <kbd>Win</kbd>+<kbd>R</kbd>, paste this line and press <kbd>Enter</kbd>. Click **Yes** if Notepad asks
   to create the file.

   ```text
   notepad %LOCALAPPDATA%\Tidemail\config.toml
   ```

3. Put in these two lines with your own values, keep the quotation marks, and save:

   ```toml
   client_id = "1234567890-abc.apps.googleusercontent.com"
   client_secret = "GOCSPX-..."
   ```

4. In Tidemail, click **Add account** (or press <kbd>Ctrl</kbd>+<kbd>K</kbd> and choose **Add account…**).
   Your browser opens; choose your account and allow the Gmail permission.

With External, the browser says "Google hasn't verified this app". That is your own client: click
**Advanced**, then **Go to Tidemail (unsafe)**. Do this only for a client that you made yourself.

Keep the secret to yourself. Do not put `config.toml` in a public place or in a bug report.

## If it does not work

| What you see | What to do |
|---|---|
| "Gmail is not set up" in Tidemail | `config.toml` is missing or not valid. Check the name (not `config.toml.txt`), the folder, and the quotation marks. |
| `invalid_client` in the browser, or "Google sign-in failed or expired" in Tidemail at the first sign-in | Check both values. Tidemail keeps the values it has read, so right-click its tray icon, choose **Quit** and start it again after a change. |
| `client_user_mismatch` in the browser | The client is Personal and you chose another Gmail account. Use the account that made the project, or make a new project with External. |
| `access_denied` in the browser | An External app is still in Testing. Publish it (see "Only for External"). |
| You must sign in again every 7 days | The same: the app is still in Testing. Publish it, then sign in again. |
| "Gmail refused access" | Enable the Gmail API in the project. Sign in again and tick the Gmail permission. |

To stop Tidemail's access, sign out in Tidemail, or remove it at
<https://myaccount.google.com/connections>.
