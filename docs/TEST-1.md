# Test 1: does the link work on your laptop and phone?

You need the laptop (Linux or Windows), the Android phone (Android 10 or newer) and one big file, about 2 GB (a long video is good). It takes about 15 minutes. You do not need a terminal.

## 1. Download

On GitHub, open the Boxcar repository, then **Releases**, and take from the newest one:

- Phone: the `.apk` file.
- Windows laptop: the `...-setup.exe` file.
- Linux (Ubuntu, Debian, Mint): the `.deb` file.
- Linux (Arch, CachyOS and other Arch-based, or any other): the `.AppImage` file.

After this, Windows, the AppImage and the phone update from inside Boxcar (**Settings**, the gear). The `.deb` is updated by downloading the new one.

## 2. Install

**Phone.** If you have the earlier test (debug) version of Boxcar on it, **uninstall it first**, once. Then tap the `.apk` file and allow "install unknown apps" when asked. Play Protect may warn you: choose to install anyway.

**Windows.** Run the `...-setup.exe`. If you see "Windows protected your PC", press **More info**, then **Run anyway**. Say **Yes** when it asks for administrator rights: that lets the phone through Windows Firewall.

**Linux (`.deb`).** Double-click it and press Install. It brings what Boxcar needs with it.

**Linux (AppImage).** Right-click it, **Properties**, **Permissions**, **Allow executing as program**, then double-click it.

**Setup is inside the app.** If something is missing, a **Needs setup** box lists it in plain words.

- On the laptop, press **Install** and type your computer password. If Boxcar cannot install it for you (an unknown or locked system, or updates waiting on Arch), the box shows the steps and a button that copies the command.
- On the phone, press **Allow** and choose **Allow** when Android asks.
- A password window needs a polkit agent. KDE and GNOME have one. A bare window manager needs one running (for example `hyprpolkitagent`, `polkit-gnome` or `polkit-kde-agent`).
- Boxcar does not switch your system to NetworkManager. If it is not the program running your network, the box says so.

**Firewalls.** You do not have to open anything. On Linux, Boxcar opens `ufw` or `firewalld` for the phone only while the Wi-Fi network is up. On Windows the installer adds the rule.

## 3. Before you start

Note down how much data your router or internet provider says you have used (router's status page, or the provider's app). This is for step 6.

On Linux the laptop's Wi-Fi is taken over by Boxcar while the test runs, so the laptop loses Wi-Fi internet unless it has a cable.

## 4. Connect

One device **starts** a Wi-Fi network and the other **joins** it. Any two work. Start with laptop and phone:

1. **Laptop:** open Boxcar, press **Connect devices** at the top, then **Start the Wi-Fi network**.
   - Linux may ask for your computer password. Type it.
   - If Windows shows a firewall question, tick **both** Private and Public, then **Allow**.
2. The laptop shows a QR code, a **key** like `abcd-efgh-jkmn` and a 6-digit **code**. On Linux it also shows what the Wi-Fi network is using, for example "5 GHz, channel 36, 80 MHz wide", and warns if it is stuck on a slow setting. Note both down.
3. **Phone:** open Boxcar, press **Connect devices**, **Join another device**, then **Scan the code** (allow the camera). If scanning does not work, type the key and the code and press **Join**.
4. Say yes to Android's questions (nearby devices, notifications, and connecting to the network).
5. The button at the top of both screens changes to **Direct Wi-Fi**.

The code lasts 2 minutes and a new one appears by itself. An older Boxcar (0.1.1) on one side: press **Older version?** to see, or type, the full network name and password.

### Also try: phone starts, laptop joins

1. **Phone:** **Start the Wi-Fi network**. Allow "Nearby devices" (on Android 12 or older: precise location). The phone's Wi-Fi must be on and its hotspot off.
2. **Laptop:** **Join another device**, type the key and code, **Join**. The laptop's normal Wi-Fi drops while joined; a network cable stays.
3. Send a file each way, then **Leave the network** on the laptop and check its usual Wi-Fi comes back.

Phone to phone and laptop to laptop work the same way, if you have a second one.

**Turn off every VPN or proxy app on the phone first** (disconnect it inside the app, and check the key or VPN icon is gone from the top of the screen). If Android's **Always-on VPN** or **Block connections without VPN** is on (Settings, search "VPN"), turn that off for the test too. Otherwise the phone may send Boxcar's connection into the VPN instead of to the laptop.

## 5. Send the file

1. On the device that is sending, press **Add files** and pick your big file. It goes onto the train. (The arrows at the top swap which device sends.)
2. Pull the lever to go. On the other device, press **Yes** to receive.
3. Watch the speed. When it finishes, the screen says **All 1 arrived**, with a line at the top saying **Check passed** and how long it took.
4. Then send a file the other way: press **Send more** and swap the direction.

While a file moves, the phone's screen does not time out. Leave Boxcar in front if you can.

The file arrives in **Downloads/Boxcar** (laptop) or **Download/Boxcar** (phone). The phone needs free space of twice the file's size.

If the laptop sleeps, its Wi-Fi is switched off or you choose another network, Boxcar should say the network went down. Start it again and join again with the new key.

If the link drops, the phone reconnects and the file carries on by itself. It tries 10 times over a few minutes; if it gives up, **clear the code box** and press **Join**. The phone shows **Last drop:** with what it knows about why. Include that line in your report.

Optional, to try this: during a transfer, turn the phone's Wi-Fi off, wait a few seconds and turn it on again. It should continue, not start over. Android may ask you to tap **Connect** again.

### vivo and iQOO phones

These phones can stop apps in the background even while they are working. If the link drops when you leave Boxcar or the screen is off, allow these for Boxcar (menu names differ between versions, so search Settings if one is missing):

- **Settings > Battery > Background power consumption management** (or **High background power consumption**): allow Boxcar.
- **Settings > Apps > Boxcar > Battery**: choose unrestricted, or allow background running.
- Turn battery saver off during the test.

Source: [dontkillmyapp.com/vivo](https://dontkillmyapp.com/vivo).

### The Shelf

On each device, press the tray button at the top (**Shelf**). Everything that arrived and passed its check is listed, newest first; a folder is one line. Try **All**, **Received** and **Sent**, then close Boxcar, open it again and check the list is still there.

- **Open** opens the file with its usual app. A computer does not open programs or scripts from here, only documents and media; use **Show in folder** for the rest.
- **Show in folder** shows it in the file manager (computer) or opens Downloads (phone, received files).
- On the phone, an `.apk` opens Android's installer, which asks you. A folder you sent from the phone cannot be opened from the Shelf.
- **Remove from list** never deletes the file. Move or delete a file and its line says it is no longer there.

## 6. Check your internet was not used

Look at the router or provider usage again. Sending 2 GB should **not** have added anything like 2 GB. Small changes are normal: other things in your home use the internet too, and some providers update the number only every few hours.

A stronger check: unplug the internet cable from your router (the one from the wall), do step 5 again, then plug it back in. The file should transfer just the same.

The app itself does not measure internet use, so it says nothing about it.

## 7. What to report back

- Laptop model and system (for example "Windows 11", "Ubuntu 24.04" or "CachyOS"), and phone model and Android version.
- Did the network start? Did the phone join? If not, the exact words of the message (a photo of the screen is fine).
- The "Wi-Fi network:" line and any "Slow network" warning on the laptop.
- File size, time taken and speed, for each direction.
- Did both say **Check passed**? Does the file open?
- Router usage before and after, and the result of the unplugged check if you did it.
- Did the laptop's normal Wi-Fi come back after stopping?

## 8. Stop and undo

1. The joined device: **Leave the network**. The other: **Stop the Wi-Fi network**. Closing Boxcar on the laptop also ends the network.
2. To remove everything: uninstall Boxcar on both, and delete the `Boxcar` folder in Downloads.
3. If the laptop's Wi-Fi does not come back, switch Wi-Fi off and on, or restart the laptop. Boxcar changes nothing that survives a restart.

On laptops where NetworkManager uses `iwd`, Boxcar runs the network itself: it borrows the Wi-Fi card from NetworkManager and gives it back when the network stops.

## If the phone joins but cannot connect (or cannot join)

A firewall on the laptop may be in the way.

- **Windows:** in "Allow an app through Windows Firewall", tick Boxcar for both Private and Public.
- **Linux:** Boxcar opens `ufw` and `firewalld` itself. If you use another firewall, or it still does not work, allow UDP port 67 and TCP port 47800 for the Wi-Fi network in your firewall's settings.
- **Windows:** turn off Mobile hotspot and internet connection sharing before starting.
