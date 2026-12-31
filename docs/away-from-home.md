# Watch your VRV Server from anywhere

A step-by-step guide for VRV Server with Tailscale and ProtonVPN. A domain name through Cloudflare is optional, as step 7.

## How it fits together

```
 iPad, phone, laptop                       The server PC at home
 +-----------------+                    +-----------------------+
 |  VRV app or     |                    |  VRV Server           |
 |  a browser      | ==== Tailscale === |  your shows           |
 +-----------------+   private network  |                       |
                                        |  torrents only        | --- ProtonVPN ---> internet
                                        +-----------------------+
```

- **VRV Server** sends your shows to your other devices.
- **Tailscale** connects your devices privately, wherever you are.
- **ProtonVPN** is only for torrents. Your videos don't go through it.

## What you need

- A PC that stays on, with VRV installed. This guide calls it **the server PC**.
- A free Tailscale account.
- If you use torrents: a **paid** ProtonVPN plan. Split tunneling isn't in the free one.
- Only for step 7: a domain name you own.

**Do steps 1 to 4 at the server PC itself**, not over a remote connection. The connection drops a few times along the way.

**Fill this in as you go.** The guide uses the examples; put your own in their place.

| | Example | Yours |
|---|---|---|
| Server PC's home address (step 1) | `192.168.1.20` | |
| Server PC's Tailscale address (step 2) | `100.64.10.20` | |
| Domain name (step 7, optional) | `vrv.example.com` | |

---

# Step 1: Turn on VRV Server

1. Open **VRV** on the server PC.
2. Go to **Settings > Media server** and turn it on.
3. If Windows asks about the firewall, choose **Allow**.
4. Press **Set it up**. A page opens in your browser.
5. Choose a password with at least 8 characters. Your devices sign in with it. If it then asks for a folder, pick the one your shows are in.
6. Back in VRV, on the same page, turn on:
   - **Keep it running when VRV is closed**
   - **Start it with Windows**
7. Write down the address VRV shows there. It looks like `http://192.168.1.20:8780`.
8. Stop the PC from falling asleep: in Windows, open **Settings > System > Power** and set sleep to **Never**. The screen can still turn off.

**Test it:** on a phone that's on your home Wi-Fi, open that address in the browser.

✅ You see VRV's sign-in page. Go on to step 2.

❌ Nothing loads? Check that the phone is on the same Wi-Fi, and that you allowed VRV Server in the firewall.

---

# Step 2: Install Tailscale

**On the server PC**

1. Download Tailscale from [tailscale.com/download](https://tailscale.com/download) and install it.
2. Click the Tailscale icon by the clock. If you don't see it, press the small **^** arrow first.
3. Choose **Log in**. Your browser opens; sign in or make an account.
4. Click the icon again. The menu shows the PC's address, which starts with **100.** Write it down.

**On your iPad and phone**

5. Install **Tailscale** from the App Store and open it.
6. Tap **Get Started**, and **Allow** when it asks to add a VPN configuration.
7. Log in with the **same account** as on the PC.
8. Turn it on. The server PC should be in the list.

**So it doesn't sign itself out**

Tailscale normally asks each device to sign in again after 180 days. Turn that off for the server PC:

9. Open [login.tailscale.com/admin/machines](https://login.tailscale.com/admin/machines).
10. Find the server PC, and open the menu at the far right of its row.
11. Choose **Disable key expiry**.

**Test it:** turn **Wi-Fi off** on your phone and keep Tailscale on. Open `http://` + the 100 address + `:8780`, for example `http://100.64.10.20:8780`.

✅ You see VRV's sign-in page. You can now watch from anywhere.

❌ Nothing loads? Check that Tailscale is on, on **both** devices, with the **same account**.

You don't have to open a port in your router. Please don't: anyone could then find your server.

*No torrents on this PC, and no ProtonVPN? Skip to step 5.*

---

# Step 3: Put VRV on ProtonVPN's Include list

**Why:** normally ProtonVPN takes over the whole PC, Tailscale included. Your videos then take a detour and stop to load. In **Include mode**, only the programs on a list use the VPN, and Tailscale gets the normal, fast connection.

## 3a: Connect ProtonVPN

1. Pause your torrents.
2. Open **ProtonVPN** on the server PC and sign in.
3. Go to **Countries > P2P** and connect to a server there. Those allow torrents.

## 3b: Switch to Include mode

4. Click **Split tunneling** on ProtonVPN's home screen, or open **Settings > Split tunneling**.
5. Turn the switch **on**.
6. Choose **Include mode**. ⚠️ Not Exclude: that does the opposite.

## 3c: Add vrv-reborn.exe

7. Under **Apps**, press the **+** beside **Add app**. A window for picking a file opens.
8. Click into the **File name** box at the bottom, paste this and press **Open**:

   ```
   %LOCALAPPDATA%\Programs\VRV REBORN MP\vrv-reborn.exe
   ```

   If Windows can't find it, VRV was installed for all users. Then use this:

   ```
   C:\Program Files\VRV REBORN MP\vrv-reborn.exe
   ```

9. `vrv-reborn.exe` is now on the list. Check that it's **ticked**, and that it's the **only** one.
10. Press **Reconnect** at the bottom. Without this, nothing changes.
11. Wait until ProtonVPN says it's connected.

## 3d: Finish

12. In ProtonVPN's settings, turn on that it starts with Windows and connects by itself. Your torrents then go on after a restart.
13. Restart the PC, so Tailscale picks up the new connection.

**What goes on the Include list**

| Program | On the list? | Why |
|---|---|---|
| `vrv-reborn.exe` (VRV) | **Yes** | VRV's own downloads and searches use the VPN |
| `VRV Server.exe` | **No** | It has to reach your iPad. Step 4 keeps its torrents in the VPN |
| `tailscaled.exe` and `tailscale.exe` | **No** | Tailscale needs the normal connection |
| Another torrent program | **Yes** | Otherwise it runs without the VPN |

**What uses which connection afterwards**

| | Goes through |
|---|---|
| Torrents in VRV and VRV Server | ProtonVPN |
| Videos to your iPad | Tailscale over your normal connection, encrypted |
| Web browser, games, everything else | Your normal connection, **not** ProtonVPN |

**Good to know**
- **Don't put Tailscale on an Exclude list** either. It sounds right, but it makes the PC show as offline in Tailscale. We tried it.
- If you use Proton's kill switch, choose **Standard**. **Advanced** blocks the whole PC while the VPN is off, and your server with it.

**Test it:** do the phone test from step 2 again.

✅ The sign-in page still opens.

❌ It doesn't? Check the first table above, press **Reconnect** and restart the PC once more.

---

# Step 4: Keep the server's torrents inside the VPN

This step matters: it's what hides your home address.

1. Make sure ProtonVPN is connected.
2. Open your server's page in a browser and sign in.
3. Go to **Settings > Torrents**.
4. Press **Choose the network**. If you've been there before, it says **Network, speed, plugins**.
5. Under **Network**, pick **ProtonVPN**. It has a **VPN** tag.
6. Press **Save**.
7. Further down, under **Downloading**, leave **Ask Proton VPN for a port** on. It makes downloads faster.

**Test it:** open **Downloads** on the server's page and start or resume a torrent.

✅ It downloads, and the settings say "Torrents run through ProtonVPN".

❌ "ProtonVPN isn't connected"? Connect ProtonVPN. The torrents go on by themselves.

If the VPN ever disconnects, the torrents stop and wait. They never switch to your normal connection.

---

# Step 5: Which address goes where

Your server PC has two addresses, and it can have a name. **You don't have to add the IP addresses to VRV Server.** It finds its own and answers to them by itself. Only a domain name has to be typed in.

| Address | Example | Where it works | Where you type it |
|---|---|---|---|
| On the PC itself | `http://localhost:8780` | Only on the server PC | Its browser |
| **Home address** | `http://192.168.1.20:8780` | At home, on your Wi-Fi or cable. No Tailscale needed | TV, console, any device at home |
| **Tailscale address** | `http://100.64.10.20:8780` | Everywhere, with Tailscale on | VRV on your iPad and phone; Cloudflare in step 7 |
| **Domain name** (optional) | `http://vrv.example.com` | Everywhere, with Tailscale on | VRV Server's settings in step 7, then any device |

**Where to find them**
- **VRV shows them:** on the server PC, in **Settings > Media server**.
- **Home address by hand:** open PowerShell, type `ipconfig`, and look for **IPv4 Address** under your Ethernet or Wi-Fi adapter. It mostly starts with `192.168.`
- **Tailscale address by hand:** click the Tailscale icon by the clock.

**Keep the home address the same**

Your router hands it out and can change it one day. To stop that:
1. Open your router's page. It's often `http://192.168.1.1`.
2. Look for **DHCP reservation**, **Address reservation** or **Static lease**.
3. Pick the server PC and reserve its address.

The Tailscale address stays the same by itself.

**What `:8780` is:** the door VRV Server listens at. You always need it behind an IP address, unless you tick **Open it without the number** in the server's **Settings > Name and addresses**.

---

# Step 6: Connect your iPad, phone or another PC

**With the VRV app (iPad and iPhone)**

1. Turn on Tailscale.
2. Open VRV and go to **Settings > Connect to a server**.
3. **Server address:** type the Tailscale address, `100.64.10.20:8780`.
4. **Password:** the one from step 1.
5. Tap **Connect**. Your shows appear in the library.

The app learns the home address from the server. At home it uses that by itself, because it's faster.

**With VRV on another Windows PC:** the same, in **Settings > Connect to a server**.

**Without the app:** open `http://100.64.10.20:8780` (with your own address) in the browser and sign in.

**Every time you watch away from home:** turn on Tailscale, then open VRV. That's all.

⚠️ An iPad or iPhone can only run **one VPN at a time**. If you turn on ProtonVPN there, Tailscale turns off and the server is gone until you switch back.

**You're done.** Step 7 only gives your server a nicer address.

---

# Step 7 (optional): Use your own domain name with Cloudflare

This lets you type `http://vrv.example.com` instead of the 100 address. It doesn't make anything faster, and everything works without it.

There are three parts: move the domain to Cloudflare, add a record with the proxy **off**, and tell VRV Server its name.

## 7a: Move your domain to Cloudflare

*Is it at Cloudflare already? Go to 7b.* The buttons for the old company are GoDaddy's; others are similar. You keep the domain where you bought it, and only its records move.

**At Cloudflare**

1. Make a free account at [cloudflare.com](https://www.cloudflare.com) and sign in.
2. Go to **Domains > Onboard a domain**, type your domain (`example.com`, without `vrv`) and continue.
3. Under **Free $0**, press **Select plan**.
4. Cloudflare lists the records it found. If you have a website or email on this domain, check that they're there. Then press **Continue to activation**.
5. Cloudflare shows **two nameservers**, like `anna.ns.cloudflare.com` and `bob.ns.cloudflare.com`. Yours have other names. **Keep this page open.**

**At GoDaddy**

6. In another tab, sign in at GoDaddy and open **Domain Portfolio > your domain > DNS**.
7. Open the **DS Records** tab. If there's an entry, delete it, and wait until it's gone. That's DNSSEC; left on, your domain can stop working after the move.
8. Open the **Nameservers** tab and press **Change Nameservers**.
9. Choose to enter your own nameservers. Replace the two old ones with Cloudflare's two, copied exactly.
10. Press **Save**. GoDaddy asks once more: confirm and press **Continue**.

**Back at Cloudflare**

11. Press **I updated my nameservers**.
12. Wait until the domain says **Active**. It can take minutes, or up to a day. Cloudflare sends an email.

## 7b: Add the record, with the proxy off

13. Open your domain in Cloudflare and go to **DNS > Records**.
14. Press **Add record** and fill it in:

   | Field | Enter | What it means |
   |---|---|---|
   | Type | **A** | A name that leads to an IP address |
   | Name | `vrv` | Makes `vrv.example.com`. Any word works |
   | IPv4 address | `100.64.10.20` | Your server PC's **Tailscale** address, without `http://` and without `:8780` |
   | Proxy status | **DNS only** | See below |
   | TTL | **Auto** | Leave it |

15. **Turn the proxy off.** Next to **Proxy status** there's a switch with an orange cloud that says **Proxied**. Click it once. The cloud turns **grey** and it says **DNS only**.
16. Press **Save**.

**Why the proxy has to be off**

| | Orange: Proxied | Grey: DNS only |
|---|---|---|
| What happens | Visitors go to Cloudflare, and Cloudflare fetches the page from your PC | The name leads straight to your PC |
| With a Tailscale or home address | ❌ Cloudflare can't reach it: "DNS points to prohibited IP" | ✅ Works |

The proxy normally hides your home address. You don't need that here: the record holds your Tailscale address, not your home's internet address, and only your own devices can open it.

## 7c: Add the name to VRV Server

VRV Server only answers to names it knows. Until you do this, it says "VRV Server doesn't answer to the name".

17. On the server PC, open `http://localhost:8780` and sign in. Or press **Open** in VRV's **Settings > Media server**.
18. Go to **Settings > Name and addresses**.
19. Under **Domain names it answers to**, type the full name: `vrv.example.com`.
    - Without `http://`, and without an IP address.
    - Several names? Put a comma between them: `vrv.example.com, tv.example.com`
    - Check the ending: `.com` and `.net` are easy to mix up.
20. Tick **Open it without the number**. Then you don't need `:8780`.
21. Press **Save**.

**Test it:** with Tailscale on, open `http://vrv.example.com`. Type the `http://` the first time.

✅ You see VRV's sign-in page. Sign in once more; the browser remembers each address separately.

❌ It doesn't open? Phones remember old addresses. Turn on Airplane Mode for 10 seconds, turn it off, check Tailscale and try again.

You can use the name in the VRV app, too: **Settings > Connect to a server**.

## 7d: Changing it later

| You want to | Do this |
|---|---|
| Move the server to another PC | At Cloudflare, press **Edit** on the `vrv` record, enter the new PC's 100 address and save. Then do 7c on the new PC |
| Add a second name | Add another record like in 7b, and add the name in 7c with a comma |
| Stop using the name | Delete the record at Cloudflare. The 100 address keeps working |

## 7e: Another way: a name that works at home without Tailscale

With the setup above, the name needs Tailscale at home, too. If you'd like a TV without Tailscale to open it, let the name lead to the **home** address, and let Tailscale carry that address to you when you're away:

1. Reserve the home address in your router (step 5).
2. At Cloudflare, enter the **home** address `192.168.1.20` in the record. The proxy stays off.
3. On the server PC, run this in PowerShell, with your own home address and `/32` behind it:

   ```powershell
   & "C:\Program Files\Tailscale\tailscale.exe" set --advertise-routes=192.168.1.20/32
   ```

4. Open [login.tailscale.com/admin/machines](https://login.tailscale.com/admin/machines), open the menu of the server PC and choose **Edit subnet routes** (it may also be called **Edit route settings**).
5. Tick `192.168.1.20/32` and save.

At home the name then works on every device. Away from home it works with Tailscale on. To undo step 3:

```powershell
& "C:\Program Files\Tailscale\tailscale.exe" set --advertise-routes=
```

---

# If something doesn't work

Try these in order. Each one tells you where the problem is.

1. **At home**, open the 192.168 address with `:8780`. If that fails, the problem is VRV Server: is the PC on, and is the server running?
2. **With Tailscale on**, open the 100 address with `:8780`. If that fails, the problem is Tailscale or ProtonVPN: go through steps 2 and 3 again.
3. **Then open the domain name.** If only that fails, the problem is in step 7.

| What you see | What to do |
|---|---|
| Server PC is offline in Tailscale | Take Tailscale off Proton's list, check for **Include mode**, reconnect ProtonVPN, restart the PC |
| Worked for months, then stopped | Sign in to Tailscale again on the server PC, then **Disable key expiry** (step 2) |
| Cloudflare error page, "DNS points to prohibited IP" | The cloud is orange. Set the record to **DNS only** (7b) |
| "VRV Server doesn't answer to the name" | Add the name in the server's settings, and look for typing mistakes (7c) |
| Browser says the page isn't secure or won't open | Type `http://` in front of the name |
| "ProtonVPN isn't connected" | Connect ProtonVPN on the server PC |
| "Another program on that computer uses port 80" | Keep using the address with `:8780` |
| Videos stop to load | Do the speed check below, or choose **Quality > 720p** in the player |

## Speed check

1. Take the iPad off your home Wi-Fi, turn Tailscale on and keep the iPad awake.
2. Look up the iPad's own 100 address in its Tailscale app.
3. On the server PC, open **PowerShell** from the Start menu and type this, with the iPad's address at the end:

```powershell
& "C:\Program Files\Tailscale\tailscale.exe" ping 100.x.y.z
```

| Answer | Meaning |
|---|---|
| `via` and a normal address | **Direct.** This is the fastest way |
| `via DERP` | **Through Tailscale's shared relay.** It's slower. Check the Include list in step 3 first; on mobile data it can be normal, so use 720p there |
| `timed out` | The iPad is asleep, or Tailscale is off on it |
