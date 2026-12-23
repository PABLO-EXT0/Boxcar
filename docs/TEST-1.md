# Test 1: does the link work on your laptop and phone?

You need the laptop (Linux or Windows), the Android phone (Android 10 or newer) and one big file, about 2 GB (a long video is good). It takes about 15 minutes. This is a plain test screen, not the train.

## 1. Download

1. On GitHub, open the Boxcar repository, then **Actions**, then **Boxcar CI**.
2. Open the newest run with a green tick on the branch `claude/project-thread-93hr9v`.
3. Scroll down to **Artifacts** and download (you must be signed in to GitHub):
   - Phone: `boxcar-android-debug-apk`
   - Linux laptop: `boxcar-linux`
   - Windows laptop: `boxcar-windows`
4. Each download is a zip file. Unzip it.

Downloads disappear after 7 days. If they are gone, press **Re-run all jobs** on that run and wait for the green tick.

## 2. Install

**Phone.** Put the `.apk` file on the phone (or download it there), tap it, and allow "install unknown apps" when asked. Play Protect may warn you: choose to install anyway. If Android says the app conflicts with the installed one, remove the old Boxcar first.

**Windows.** Run the `...-setup.exe`. If you see "Windows protected your PC", press **More info**, then **Run anyway**.

**Linux (Ubuntu, Debian, Mint).** In a terminal, in the unzipped `deb` folder:

```sh
sudo apt install ./*.deb network-manager nftables pkexec
```

(If it says there is no package `pkexec`, use `policykit-1` in its place.) On other Linux systems use the `.AppImage` in the `appimage` folder: make it executable and run it. It needs the same three things.

## 3. Before you start

Note down how much data your router or internet provider says you have used (router's status page, or the provider's app). This is for step 6.

On Linux the laptop's Wi-Fi is taken over by Boxcar while the test runs, so the laptop loses Wi-Fi internet unless it has a cable.

## 4. Connect

1. **Laptop:** open Boxcar and press **Start the Wi-Fi network**.
   - Linux may ask for your computer password. Type it.
   - Windows may show a firewall question. Tick **both** Private and Public, then **Allow**.
2. The laptop shows a network name, a password and a 6-digit code.
3. **Phone:** open Boxcar and type those three in. Spaces in the password do not matter.
4. Press **Connect to the computer**. Say yes to Android's questions (nearby devices, notifications, and connecting to the network).
5. Both screens should say **Connected**.

The code lasts 2 minutes and a new one appears by itself. Turn off any VPN on the phone for this test.

## 5. Send the file

1. Press **Pick a file and send it** on either device and choose your big file.
2. Watch the speed. When it finishes, both screens should say **Check passed** and the time it took.
3. Then send a file the other way.

The file arrives in **Downloads/Boxcar** (laptop) or **Download/Boxcar** (phone). The phone needs free space of twice the file's size.

Optional, to try carrying on after a drop: during a transfer, turn the phone's Wi-Fi off and on again. When the phone says it is not connected, **clear the code box** and press **Connect to the computer**. It should continue, not start over.

## 6. Check your internet was not used

Look at the router or provider usage again. Sending 2 GB should **not** have added anything like 2 GB. Small changes are normal: other things in your home use the internet too, and some providers update the number only every few hours.

A stronger check: unplug the internet cable from your router (the one from the wall), do step 5 again, then plug it back in. The file should transfer just the same.

The app itself does not measure internet use, so it says nothing about it.

## 7. What to report back

- Laptop model and system (for example "Windows 11" or "Ubuntu 24.04"), and phone model and Android version.
- Did the network start? Did the phone join? If not, the exact words of the message (a photo of the screen is fine).
- File size, time taken and speed, for each direction.
- Did both say **Check passed**? Does the file open?
- Router usage before and after, and the result of the unplugged check if you did it.
- Did the laptop's normal Wi-Fi come back after stopping?

## 8. Stop and undo

1. Phone: **Leave the network**. Laptop: **Stop the Wi-Fi network**. Closing Boxcar on the laptop also ends the network.
2. To remove everything: uninstall Boxcar on both, and delete the `Boxcar` folder in Downloads.
3. If the laptop's Wi-Fi does not come back, switch Wi-Fi off and on, or restart the laptop.

## If the phone joins but cannot connect (or cannot join)

A firewall on the laptop may be in the way.

- **Windows:** in "Allow an app through Windows Firewall", tick Boxcar for both Private and Public.
- **Linux with `ufw` turned on:** run these, then try again.

  ```sh
  sudo ufw allow 67/udp
  sudo ufw allow 47800/tcp
  ```

  Undo them afterwards with `sudo ufw delete allow 67/udp` and `sudo ufw delete allow 47800/tcp`.
- **Windows:** turn off Mobile hotspot and internet connection sharing before starting.
