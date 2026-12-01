# Unofficial search plugins for rqbit

Search plugins for the torrent search in **VRV (REBORN MP)**: **Downloads → Search**, and **Find** on an episode. VRV downloads with [rqbit](https://github.com/ikatson/rqbit), which is built into the app. rqbit by itself has no search, so these files only work in VRV.

**Unofficial** because they are not part of VRV. VRV comes with no search plugins, and its installer has none of these in it: you add the ones you want yourself. The sites have nothing to do with this project, and a plugin being listed here is not a recommendation of its site. Nobody at these sites, at rqbit or at qBittorrent made or checked these files.

Only download what you have the right to.

## The plugins

| Plugin | Site | It reads | Categories | Last checked |
|---|---|---|---|---|
| [`nekoBT.toml`](nekoBT.toml) | nekobt.to | the site's JSON search | `all` | 2026-11-30 with VRV 2026.11.30.6: one search, 50 results |
| [`nyaasi.toml`](nyaasi.toml) | nyaa.si | the results page | `all`, `anime`, `books`, `music`, `pictures`, `software`, `tv`, `movies` | 2026-11-30 with VRV 2026.11.30.6: one search, 150 results from two pages |

Both are **site descriptions**: a `.toml` file with no code in it. It says where the site's search is and which field or table cell is a result's name, link, size, seeders and date. VRV makes the request and reads the answer itself. They need **VRV 2026.11.30.6 or later**; older versions don't read `.toml` plugins.

## Add one to VRV

1. Open the plugin's file in the table above and download it (**Download raw file**, at the top right of the file).
2. In VRV, go to **Downloads → Search** and press **Plugins folder**. With no plugins yet, the button is **Open the plugins folder**. It opens `%APPDATA%\VRV-REBORN\plugins`.
3. Put the file in that folder. VRV lists it within a second or two, without a restart. When it can't use a file, it says why under the search row.

Searches go out the way torrents do, over the network chosen under **Downloads → Network**. With a VPN adapter chosen there, the site sees the VPN.

To remove a plugin, delete its file from that folder.

## When a site changes

A site that changes its pages or its address stops giving results. A description is plain text, so you can open it in Notepad and fix the address or the selector. `nyaasi.toml` says where a mirror's address goes.

## Write your own

The format is at the top of [`crates/search/src/site.rs`](../crates/search/src/site.rs), with an example for a site that answers in JSON and one for a site with a results page. For a site that needs more than a description can say, VRV also runs Lua scripts, sandboxed: see the top of [`crates/search/src/lib.rs`](../crates/search/src/lib.rs).

## Credits

- `nekoBT.toml` uses the same search address and fields as the qBittorrent search plugin `nekoBT.py` (v1.0) by tolotp.
- `nyaasi.toml` uses the same search address and table cells as the qBittorrent search plugin `nyaasi.py` (v1.3) by Joost Bremmer.

The descriptions are part of this repository and under its licence, GPL-3.0.
