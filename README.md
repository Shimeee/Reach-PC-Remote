# Reach

Control your Windows PC from your Android phone: see its screen, use the phone as a mouse and keyboard, and turn the PC on and off. It also works the other way round: show the phone on the PC and use it from there.

![The Android app before and after connecting, and the window on the PC](docs/reach.png)

*The colored bars are a test picture. Your PC's screen appears there.*

## What it does

- **Mouse and keyboard.** The phone becomes a touchpad with left and right click, scrolling, dragging and shortcut keys. Typing works in any language your phone keyboard has, and at the Windows sign-in screen.
- **The PC's screen on the phone**, with its sound. Tap, drag and enlarge it.
- **Power.** Lock, sleep, restart, shut down or set a timer. At home, the phone can also turn the PC on.
- **Media keys and volume.**
- **Files and clipboard**, both ways. Other Android apps can share to the PC directly.
- **The phone's screen on the PC**, used with the PC's mouse and keyboard.
- **From outside home**, if you switch it on. No account and no changes to your router.

## Install

You need a 64-bit Windows 11 PC and a phone with Android 8 or newer (64-bit ARM). Sending files from the PC to the phone needs Android 10, and typing on the phone from the PC needs Android 13.

1. Get `Reach.zip` and `Reach.apk` from [Releases](https://github.com/Shimeee/Reach-PC-Remote/releases).
2. On the PC, unzip `Reach.zip`, open `Reach.exe` and choose **Set up this PC**. Windows asks for your approval, because Reach runs as a service. The programs aren't signed, so Windows may show a warning: choose **More info**, then **Run anyway**.
3. Install `Reach.apk` on the phone. Android asks you to allow installing from that source.
4. On the PC choose **Pair a phone**, and scan the code with the app.

To remove it, open a terminal as administrator and run `& "$env:ProgramFiles\Reach\reach-host.exe" uninstall`.

## Good to know

- **Turning the PC on** uses Wake on LAN. The phone has to be at home, the PC needs a network cable, and its mainboard has to support it.
- **From outside**, Reach first looks for a direct connection. If there is none, everything passes through the free public relays of the [iroh](https://www.iroh.computer/) project. They are slow: enough for the mouse, the keyboard and a simple picture, not for films. The PC must be on and awake.
- **Showing the phone on the PC** works at home only, without sound. Android asks for your permission every time. Using the phone from the PC also needs an accessibility service, which you switch on yourself.
- **Protected videos and apps** can stay black, in both directions.

This is a young project. Outside connections and showing the phone on the PC were tested with an Android emulator so far, not on many real phones and networks.

## Security and privacy

There is no account, no advertising and no tracking.

- A phone has to scan a code that works once, for three minutes, and only an administrator can show one. You can remove a phone at any time.
- All connections use TLS. The phone accepts only the certificate it saw in the code, and proves itself with a key of its own.
- Use from outside is off until an administrator turns it on. Only phones that connected at home since then get in. The relays cannot read what passes through them, but they do see the internet addresses of both sides.
- The service runs as SYSTEM, because the sign-in screen allows nothing less. Files and the clipboard are handled with the rights of the signed-in user.

A paired phone can do almost anything on your PC that you can. Remove it if you lose it.

## Build it yourself

The PC programs need Rust (MSVC):

```powershell
cargo build --release
```

This makes `Reach.exe` and `reach-host.exe` in `target/release`. Keep them in the same folder.

The Android app needs JDK 17 and the Android SDK (platform 35):

```powershell
cd android
.\gradlew.bat assembleDebug
```

For a release build, create `android/keystore.properties` with `storeFile` and `password`. The key's alias has to be `reach`.

### Tests

```powershell
cargo test
cargo build --release -p far-phone
node tests/protocol.mjs
```

The other end-to-end tests are in `tests` as well: `files`, `sound`, `screen`, `far`, `cast` and `h264`. Run them one at a time. They start `reach-host agent --dev`, which only writes down what it would do: it moves no real mouse and shuts nothing down.

| Folder | What is in it |
| --- | --- |
| `host` | The Windows service: network, input, screen, sound, files |
| `app`, `ui` | The window and tray icon (Tauri) |
| `android` | The Android app (Kotlin, Compose) |
| `tests` | End-to-end tests, with a stand-in for the phone |
| `tools` | Collects the licenses of the libraries |

## License

[MIT](LICENSE). The libraries inside have their own licenses, listed in `THIRD-PARTY-NOTICES.txt` in each release.
