# Testing by hand

Automatic tests simulate several network interfaces with loopback addresses. That covers
balancing, data caps, refused and vanishing interfaces, but not whether Windows really sends
the traffic through the chosen adapter. This guide does.

## Two internet connections at once

You need two connections with different providers, for example Ethernet or Wi-Fi, and a
phone connected by USB with tethering turned on. **This uses the phone's data plan.**

Turn off any VPN first. While one is active, it is the preferred connection, and Vela does
not combine it with direct ones.

1. Both connections must be listed, the one that Windows prefers first:

   ```powershell
   .\target\release\vela-cli.exe interfaces
   ```

   The phone usually shows up as `Ethernet`. Note the numbers under "this month".

2. Open Task Manager, *Performance*, and keep both adapters in view.

3. Download a file of a few hundred megabytes from a server that limits the speed of each
   visitor or is faster than either line:

   ```powershell
   .\target\release\vela-cli.exe --bond get <URL> -o C:\Downloads
   ```

4. Expected:
   - Task Manager shows traffic on both adapters at the same time.
   - `interfaces` shows that both numbers grew, together by about the size of the file.
   - The download is faster than without `--bond`.

5. Repeat and unplug the phone in the middle. The download must continue on the other
   connection and finish.

If only one adapter carries traffic, look for "dropping a network interface" in the log in
`%LOCALAPPDATA%\Vela\cli\logs`. Some servers refuse a second address; that is detected and
remembered for 30 days, so try another server.

## Metered connections

Mark a network as metered in the Windows settings (*Network & internet*, then the properties
of the connection). `interfaces` must then show `metered` for it.

## Ctrl+C

Start a download, press Ctrl+C, and continue it with `resume`. It must not start over.
