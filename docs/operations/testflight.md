# iOS builds for TestFlight

The `testflight` workflow builds the iOS app (the Tauri 2 shell in `apps/device-shell`, bundle identifier `app.limiara.shell`) in release mode, signs it for App Store distribution and uploads it to App Store Connect, where it appears in TestFlight. This runbook is for the Apple Developer account holder: it lists what to set up once in Apple's portals and in GitHub, and how to run a build.

::: danger Keep signing material private
The API key, the certificate and their passwords are credentials for the Apple Developer account. Never paste them into a chat, an issue, a pull request or a commit, and never send them by email. Enter them only in the GitHub secret form described below. If one is exposed, revoke it in App Store Connect or the Developer portal straight away and create a new one.
:::

## How the workflow works

- **When it runs:** only when asked, from **Actions → testflight → Run workflow**, or when a tag such as `ios-v0.1.0` is pushed. It never runs for pull requests or ordinary pushes, so code from a fork can never reach the signing secrets.
- **Where the secrets live:** in the GitHub environment `testflight`. The job names that environment, so any protection on it, such as required reviewers, applies before the job receives a secret.
- **Missing secrets:** the first step fails at once with the names of any missing secrets. It never prints a value.
- **Signing:** by default the workflow uses automatic signing with the App Store Connect API key: Xcode creates or reuses the distribution certificate and the App Store profile itself, so no certificate or profile secret is needed. If that is not possible for the account, four optional secrets switch it to manual signing with a distribution certificate and two profiles (see [Manual signing](#manual-signing)).
- **Two targets:** the app carries a widget extension, `app.limiara.shell.activity`, which draws what is in progress on the lock screen and in the Dynamic Island ([ADR 0054](../adr/0054-notifications-the-phone-writes.md)). `scripts/ios-activity-extension.sh` adds it to the Xcode project Tauri generates, with the same team, the app's two version numbers and no entitlement. It is signed with the app: automatically by default, or with a profile of its own under manual signing.
- **Versions:** the marketing version (`CFBundleShortVersionString`) is the `version` in `apps/device-shell/src-tauri/tauri.conf.json`. The build number (`CFBundleVersion`) is the workflow's run number, so each run uploads a new build; a re-run of the same run uses `<run number>.<attempt>`. A pushed tag must match the marketing version: `ios-v0.1.0` builds `0.1.0`.
- **Xcode:** the workflow runs on GitHub's `macos-26` image and builds with the newest Xcode 27 or later installed there (`scripts/select-xcode.sh`), because from April 2027 App Store Connect accepts only builds made with the iOS 27 SDK (warning 90725, #452). Until 1 April 2027, an image without Xcode 27 builds with its newest release Xcode and the run shows a warning; from that date the run stops at **Select Xcode** before anything is built. The `ios` simulator workflow uses the same image and Xcode.
- **Languages:** a manual run also offers the languages `apps/web/src/locales/catalogues.json` lists as previews, before their translation review, marked "(preview)" in Settings → Language (ADR 0042 §10). A pushed `ios-v*` tag offers reviewed languages only. Submit only a tag's build to the App Store, never a manual run's.
- **Privacy manifest:** the app carries `PrivacyInfo.xcprivacy` (`apps/device-shell/src-tauri/PrivacyInfo.xcprivacy`), which the same script copies into the Xcode project as a resource of the app. See [The privacy manifest](#the-privacy-manifest).
- **Release checks:** before uploading, the workflow checks that the web build and the app contain no debug-only code (the `/__ui` showcase, the forced-state probes, the Contacts fixture client and the debug simulator's push hook), that the app is signed for distribution with production push notifications and the time-sensitive entitlement, that its versions and export compliance key are as expected, and that the widget extension is inside it with the identifier `app.limiara.shell.activity`, the app's versions, a distribution signature and neither a push nor an App Group entitlement, and that the app carries its privacy manifest, declaring no tracking. The script is `scripts/check-ios-release-build.sh`.
- **Clean-up:** the key file and any decoded certificate sit in the runner's temporary directory with owner-only permissions. With manual signing, the Tauri CLI imports the certificate into a temporary keychain and deletes it when it exits. The last step deletes the files, any keychain left behind and the installed provisioning profiles, even when the build fails.

## 1. Register the App IDs

In the [Apple Developer portal](https://developer.apple.com/account/resources/identifiers/list), under **Certificates, Identifiers & Profiles → Identifiers**:

1. Add an identifier of type **App IDs**, then **App**.
2. Description: `Limiara`. Bundle ID: **Explicit**, `app.limiara.shell`.
3. Under **Capabilities**, enable **Push Notifications**. This matches the entitlement `aps-environment` (`apps/device-shell/src-tauri/Entitlements.ios.plist`); the workflow sets it to `production` for distribution builds.
4. Enable **Time Sensitive Notifications** too. It is required: the app carries the entitlement `com.apple.developer.usernotifications.time-sensitive` for the reminder and the arrival prompt ([ADR 0054](../adr/0054-notifications-the-phone-writes.md) §5), and a signed build fails while the App ID, or the profile, does not allow it. On an App ID registered before this was needed, open it, turn the capability on and save. With automatic signing nothing else should be needed: Xcode makes the profile again. With [manual signing](#manual-signing), Apple marks the existing `app.limiara.shell` profile invalid: make it again, download it and replace the `IOS_APP_STORE_PROFILE_BASE64` secret. The extension's App ID and profile do not change.
5. Leave every other capability off. Background pushes (`remote-notification`) are declared in the app's `Info.plist` and need no App ID capability, the app's keychain items use the app's default access group, and Live Activities need no capability: the app declares them in its `Info.plist` (`NSSupportsLiveActivities`) and takes no push token for them.

Then add a second identifier for the widget extension, in the same way:

1. Type **App IDs**, then **App**.
2. Description: `Limiara activity`. Bundle ID: **Explicit**, `app.limiara.shell.activity`. It must start with the app's own identifier.
3. Enable no capability. The extension has no entitlement, no App Group and no push.

The extension needs no app record of its own in App Store Connect: it ships inside the app.

The APNs authentication key the server uses to send pushes is separate from this workflow; see [ADR 0030](../adr/0030-push-notifications.md).

## 2. Create the app record

In [App Store Connect](https://appstoreconnect.apple.com/apps), choose **Apps → + → New App**:

- Platform: **iOS**.
- Name: `Limiara` (or the name the app will have in the App Store).
- Primary language as appropriate.
- Bundle ID: `app.limiara.shell`, as registered in step 1.
- SKU: any unique internal reference, for example `limiara-ios`.
- User access: **Full Access**, unless only some team members should see the app.

Once it exists, open **App Information** and note the **Apple ID**, a number. It is not secret. Save it as the `testflight` environment's variable `APP_STORE_APP_ID` (see step 4): the upload tool needs it on accounts where it cannot tell the app from its bundle identifier alone.

## 3. Create the App Store Connect API key

In App Store Connect, open **Users and Access → Integrations → App Store Connect API**, under **Team Keys**:

1. Choose **Generate API Key** (or **+**). Name it, for example, `GitHub TestFlight`.
2. Choose the access role:
   - **Admin** for automatic signing, the default. Xcode creates the cloud-managed distribution certificate and the App Store profile with this key. Tauri's iOS signing guide asks for Admin access for this, and keys with lower roles are refused cloud-managed distribution signing.
   - **App Manager** is enough for uploading builds. Use it only together with [manual signing](#manual-signing), where the certificate and the profile come from secrets instead.
3. Note the **Issuer ID** shown above the list of keys, and the new key's **Key ID**.
4. Download the private key, `AuthKey_<Key ID>.p8`. Apple lets you download it **only once**. Keep it in a password manager or delete it after creating the secret; it can always be revoked and replaced.

## 4. Create the GitHub environment and its secrets

In the GitHub repository, open **Settings → Environments → New environment** and name it exactly `testflight`. Then:

1. Under **Deployment protection rules**, add **Required reviewers** (for example yourself), so every run waits for approval before it receives the secrets.
2. Under **Deployment branches and tags**, choose **Selected branches and tags** and allow `main` and the tag pattern `ios-v*`.
3. Add these **environment secrets**. Each value is entered only in GitHub's secret form.

| Secret | Value |
| --- | --- |
| `APPLE_TEAM_ID` | The 10-character Team ID, shown under **Membership details** in the Developer account. |
| `APP_STORE_CONNECT_API_KEY_ID` | The key's **Key ID** from step 3. |
| `APP_STORE_CONNECT_API_ISSUER_ID` | The **Issuer ID** from step 3. |
| `APP_STORE_CONNECT_API_KEY_P8_BASE64` | The `.p8` file, base64-encoded (below). |

4. Optionally, add the environment **variable** (not a secret) `APP_STORE_APP_ID` with the Apple ID from step 2.
5. Only if App Store Connect issues an export compliance code (see Export compliance below): add it as the environment **variable** `APP_STORE_EXPORT_COMPLIANCE_CODE`.

To base64-encode the key on a Mac and copy it to the clipboard, run this in Terminal, in the folder holding the file, and paste the clipboard into the secret's value:

```sh
base64 -i AuthKey_XXXXXXXXXX.p8 | pbcopy
```

On Windows, in PowerShell in the folder holding the file:

```powershell
[Convert]::ToBase64String([IO.File]::ReadAllBytes((Resolve-Path "AuthKey_XXXXXXXXXX.p8").Path)) | Set-Clipboard
```

On Linux or WSL, `base64 -w0 AuthKey_XXXXXXXXXX.p8` prints it on one line.

Clear the clipboard afterwards by copying something else. Encode the file exactly as downloaded, without opening and saving it in an editor. The workflow ignores line breaks in the secret, removes a byte-order mark and Windows line endings from the decoded key, and stops with a message if it is not an App Store Connect key (an EC P-256 private key).

### Place lists

The app can offer a country's towns, areas and streets from a list inside it ([ADR 0046](../adr/0046-guided-create.md) §4.5). The files are not in this repository. They are in a private store the owner keeps, and `apps/device-shell/src-tauri/place-lists.json` names each one with its size and SHA-256.

This is optional. Without it a build goes on, the app has no lists, and the run's summary says **No place lists in this build**. To have them, create:

1. In the private store, a GitHub repository, the file `RELEASE/FILE` as `place-lists.json` names them: today `2026-10/gb.places`.
2. A **GitHub App** in the organization that owns the store: no webhook, the single repository permission **Contents: Read-only**, and **Only on this account**. Generate a private key for it, and install it on that one repository only.
3. Three more secrets in the `testflight` environment, and nowhere else:

| Secret | Value |
| --- | --- |
| `PLACE_LISTS_REPOSITORY` | The store as `owner/name`. It is a secret so that no log shows it. |
| `PLACE_LISTS_APP_ID` | The app's **Client ID**. |
| `PLACE_LISTS_APP_KEY` | The whole text of the private key's `.pem` file, with its first and last lines. |

Each run gets its own token from the app. It reads that one repository and stops working after an hour at most. Delete the `.pem` file once the secret is saved. To replace the key, generate another, replace the secret, then delete the old key in the app's settings.

With only some of the three, with an app that is not installed on the store, or with a file that is not the one named, the run fails. After the build the workflow checks that the lists are in the app, and the summary names them.

To build an app with the lists on your own computer, put the files in a folder and give its full path: `TAURI_PLACE_LISTS=/path/to/folder cargo tauri ios build`.

### Manual signing

Use manual signing only if automatic signing cannot be used, for example because the API key must not have the Admin role. Add all four of these secrets; the workflow rejects a partial set and names each one that is not set. An environment that already has the first three, from before the widget extension existed, must add the fourth, `IOS_ACTIVITY_EXTENSION_PROFILE_BASE64`, before its next run, or remove all three to sign automatically:

| Secret | Value |
| --- | --- |
| `IOS_DISTRIBUTION_CERTIFICATE_P12_BASE64` | An **Apple Distribution** certificate with its private key, exported from Keychain Access as a `.p12`, base64-encoded. |
| `IOS_DISTRIBUTION_CERTIFICATE_PASSWORD` | The password chosen when exporting the `.p12`. |
| `IOS_APP_STORE_PROFILE_BASE64` | An **App Store Connect** provisioning profile for `app.limiara.shell` that includes that certificate, base64-encoded. |
| `IOS_ACTIVITY_EXTENSION_PROFILE_BASE64` | An **App Store Connect** provisioning profile for `app.limiara.shell.activity`, the widget extension, that includes the same certificate, base64-encoded. |

To create them:

1. In the Developer portal, **Certificates → +**, choose **Apple Distribution**, upload a certificate signing request made with Keychain Access (**Certificate Assistant → Request a Certificate From a Certificate Authority**), download the certificate and open it to add it to the login keychain.
2. In Keychain Access, expand the certificate, select it with its private key, choose **File → Export Items**, save it as a `.p12` and set a strong password.
3. In the Developer portal, **Profiles → +**, choose **App Store Connect**, select the App ID `app.limiara.shell` and the certificate from step 1, and download the `.mobileprovision` file. Make it after the App ID has both capabilities of [step 1](#1-register-the-app-ids): a profile carries only what was enabled when it was made.
4. Do the same again for the App ID `app.limiara.shell.activity`, with the same certificate.
5. Encode the three files in the same way as the key:

```sh
base64 -i distribution.p12 | pbcopy
base64 -i Limiara_App_Store.mobileprovision | pbcopy
base64 -i Limiara_Activity_App_Store.mobileprovision | pbcopy
```

The workflow checks that the extension's profile is one for `app.limiara.shell.activity`, installs it beside the app's and names it in the export options, so the export signs each target with its own profile. It logs nothing of either.

Before building, the workflow checks that the certificate opens with its password, is an Apple Distribution certificate and belongs to `APPLE_TEAM_ID`; it logs only the certificate's expiry date. The Tauri CLI then imports it into a temporary keychain for the build and deletes it afterwards, and the workflow's clean-up step deletes any keychain that is left. A profile expires with its certificate, after a year; renew both and replace the secrets before then.

## 5. Run a build and find it in TestFlight

First run the `ios` workflow by hand on `main` (**Actions → ios → Run workflow**), wait for it to pass, and check that its commit is the one you will release. It otherwise runs only at night, and nothing in `testflight` checks that it passed.

- **Manually:** **Actions → testflight → Run workflow** on `main`. The optional `build_number` input replaces the run number, for example to continue a numbering started elsewhere; it must be higher than every build already uploaded for that version. `keep_ipa` keeps the signed `.ipa` as a workflow artifact for 7 days, which is off by default.
- **From a tag:** after raising `version` in `tauri.conf.json` on `main`, push a matching tag:

```sh
git tag ios-v0.1.0
git push origin ios-v0.1.0
```

With required reviewers, approve the run under **Review deployments**. Expect a run to take 20 to 40 minutes. When it succeeds, its summary names the uploaded version and build.

App Store Connect then processes the build, which usually takes 5 to 30 minutes, and emails the account holder when it is ready or if it was rejected. Find it in App Store Connect under **Apps → Limiara → TestFlight → iOS Builds**. Add internal testers under **Internal Testing**; external testers also need the build to pass TestFlight review. Testers install it with the TestFlight app on their iPhone.

### The icon and the description

- **Icon:** the source is `apps/device-shell/src-tauri/icons/app-icon.svg`, drawn after the Buchochelliq Labs logo: a chrome light bulb shaped like a Q, with a neon elephant for its filament and bubbles rising beside it. `icons/app-icon.png` is that drawing at 1024 by 1024 pixels. `cargo tauri ios init` gives the generated Xcode project Tauri's stock icon, so after it the workflow runs `scripts/ios-app-icon.sh`, which writes every iOS size from `app-icon.png` with `cargo tauri icon` and fails the run if the App Store size was not written. `icons/icon.png` is the same icon at 512 pixels, which Tauri's build embeds as the window icon. After changing the drawing, render both PNGs again from the SVG at those sizes, with the alpha channel kept (Tauri's build refuses an icon without one).
- **Description:** what testers read about the app in TestFlight comes from `apps/device-shell/app-description.txt`, which starts from the About screen's words. After the upload, the step **Set the TestFlight description** sends it to App Store Connect as the app's beta description with the same API key (`scripts/testflight-description.py`): it updates every language that has one, or adds English (UK). A failure there is a warning and the run stays green, because the build is already uploaded. The App Store listing's own description is written in App Store Connect when the app is first submitted for review; this text is the starting point.

## 6. Export compliance

Every app uploaded to App Store Connect must declare whether it uses encryption, because the upload counts as an export from the United States. Apple's `ITSAppUsesNonExemptEncryption` key in `Info.plist` answers this in advance: `NO` means the app uses no encryption or only encryption that is exempt from export documentation, typically the encryption built into iOS, such as HTTPS through Apple's networking APIs; `YES` means anything else. Apple's guidance is in [Complying with encryption export regulations](https://developer.apple.com/documentation/security/complying-with-encryption-export-regulations).

The app brings its own encryption rather than relying only on the encryption in iOS:

- the on-device copy of the workspace is encrypted with SQLCipher, built with its own copy of OpenSSL (ADR 0024, "Encryption at rest");
- its connections to the server use TLS through rustls, not Apple's networking stack.

Both use standard, published algorithms (AES and the TLS cipher suites); nothing is proprietary.

The account holder answered App Store Connect's encryption questions (**App Information → App Encryption Documentation**) with **standard encryption algorithms instead of, or in addition to, using or accessing the encryption within Apple's operating system**, and not distributed in France. App Store Connect concluded that no documents need to be uploaded and issued no compliance code. On that basis the account holder decided to declare the key as **`NO`** (`apps/device-shell/src-tauri/Info.ios.plist`), as App Store Connect suggests, so that builds do not ask the encryption questions again. The release check fails if the built app declares anything else.

What this means in practice:

1. **Distribution in France** needs a French encryption declaration. Before adding France, answer the encryption questions again in App Store Connect. If Apple then issues an export compliance code, change the key back to `YES` and add the code as the `testflight` environment variable `APP_STORE_EXPORT_COMPLIANCE_CODE`: the workflow writes it into the app's `Info.plist` as `ITSEncryptionExportComplianceCode` and the release check confirms it. Without the code, uploads fail with altool error 90592, "Invalid Export Compliance Code".
2. **A change in the app's encryption**, such as a proprietary algorithm or encryption offered to users as a feature, means answering the questions again and reviewing this declaration.
3. Using standard encryption can also require a yearly self-classification report to the US Bureau of Industry and Security. Apple's guidance covers when; the account holder, with legal advice if needed, decides whether it applies.

## The privacy manifest

Apple asks every app to say, in a file named `PrivacyInfo.xcprivacy` inside it, whether it tracks, what data it collects, and why it calls certain system APIs ("required reason APIs"). The categories and reason codes below are Apple's, read on developer.apple.com on 2026-12-23 (*Describing use of required reason API* and the `NSPrivacyAccessedAPIType` reference).

| Declared | Value | Why |
| --- | --- | --- |
| Tracking | `false`, no tracking domains | The app has no advertising, no analytics and no third-party SDK that tracks. |
| Collected data types | none | Nothing is collected by the app's publisher: what a member enters goes to the server their own workspace names, or stays on the phone. The account holder answers the App Store's privacy questions for the service as a whole, and should add types here if those answers name any. For a route a member asks for, MapKit sends the phone's position to Apple. That is not declared: Apple says an app uses this list for data it or its partners can access, and "You are not responsible for disclosing data collected by Apple" for its frameworks, MapKit named ([App privacy details](https://developer.apple.com/app-store/app-privacy-details/), read on 2026-12-27). The app itself gets no position. |
| User defaults | `CA92.1` | The native plugins keep the app's own settings in its own defaults: the Settings page's values and what the arrival prompt has asked. No App Group shares them. |
| File timestamps | `C617.1` | Files in the app's own container only: the app's code and its database engine read the size and times of their own files, the energy reports are listed with their creation dates, and the arrival prompt dates a file of its own. |

Not declared, and to check when a build exists:

- **System boot time** and **active keyboards**: nothing the app's own Swift or Rust calls. Whether a library it links names `mach_absolute_time` is not known from the sources alone.
- **Disk space**: the app never reads the free or total space. The database engine built into it does call `statfs`, which Apple lists in this category, to learn what kind of volume a file is on. None of Apple's reasons for the category describes that, so none is declared; see the roadmap for the choice.
- CI's iOS simulator job prints which of the listed C calls the built executable names ("required-reason C calls the executable names"). If App Store Connect answers an upload with a notice about a missing API declaration, it names the category: add it to the file with a reason that is true, or remove the call.

The widget extension has no manifest of its own: it calls none of these APIs.

## What the runs have confirmed

The workflow has built, signed, checked and uploaded the app many times since November 2026; the run of 25 December 2026 (commit `da1480c`) did so with the widget extension, the privacy manifest and the time-sensitive entitlement in place. So automatic signing makes the certificate and both profiles, the release checks pass, and App Store Connect accepts the upload.

A run does not show how Apple's processing and review end, or how the app behaves on a phone. Look in App Store Connect for the first, and try the build for the second. The roadmap lists what is still to be checked on an iPhone.

If a run fails, its log shows the failing step; no secret value appears in it.
