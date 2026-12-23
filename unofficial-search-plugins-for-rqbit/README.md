# Unofficial search plugins for rqbit

Search plugins for the torrent search in **VRV (REBORN MP)**: **Downloads → Search**, and **Find** on an episode. VRV downloads with [rqbit](https://github.com/ikatson/rqbit), which is built into the app. rqbit by itself has no search, so these files only work in VRV.

**Unofficial** because they are not part of VRV. VRV comes with no search plugins, and its installer has none of these in it: you add the ones you want yourself. The sites have nothing to do with this project, and a plugin being listed here is not a recommendation of its site. Nobody at these sites, at rqbit or at qBittorrent made or checked these files.

Only download what you have the right to.

## The plugins

| Plugin | Site | It reads | Categories | Last checked |
|---|---|---|---|---|
| [`nekoBT.toml`](nekoBT.toml) | nekobt.to | the site's JSON search | `all` | 2026-11-30 with VRV 2026.11.30.6: one search, 50 results |
| [`nyaasi.toml`](nyaasi.toml) | nyaa.si | the results page | `all`, `anime`, `books`, `music`, `pictures`, `software`, `tv`, `movies` | 2026-11-30 with VRV 2026.11.30.6: one search, 150 results from two pages |

### Stremio addons (films and shows, by IMDb id)

In [`imdb-addons/`](imdb-addons). These addons find torrents by IMDb id, not by text, so VRV first looks the title up in Stremio's catalog (Cinemeta) and then asks the addon. Search for a film by its name (`Dune`), an episode by name and number (`Breaking Bad S01E01`, `Frieren 05`, `Show 2x05`), or give the id yourself (`tt0903747 S01E01`). They need **VRV 2026.12.15.2 or later**; older versions skip them and say why.

| Plugin | Addon | It reads | Last checked |
|---|---|---|---|
| [`torrentio.toml`](imdb-addons/torrentio.toml) | torrentio.strem.fun | `streams`: name and seeders/size from the title, trackers from `sources` | 2026-12-15 with VRV 2026.12.15.2: `Dune` 500 results, `Breaking Bad S01E01` 288, `Frieren 05` 210 |
| [`comet.toml`](imdb-addons/comet.toml) | comet.feels.legal | `streams`: file name and exact size from `behaviorHints`, seeders from the description when it has them | 2026-12-15 with VRV 2026.12.15.2: `Dune` 1,233 results, `Breaking Bad S01E01` 510, `Frieren 05` 229 |
| [`stremthru-torz.toml`](imdb-addons/stremthru-torz.toml) | StremThru Torz (p2p store, no debrid) | `streams`: file name and exact size from `behaviorHints`, seeders from the description. Its answers name no trackers, so peers come from DHT | 2026-12-15 with VRV 2026.12.15.2: `Dune` 432 results, `Breaking Bad S01E01` 269, `Frieren 05` 97 |

Each was checked with live searches through VRV over a VPN: a film by name, an episode by name, an anime episode by its romaji name (`Sousou no Frieren 05` finds the same show) and an id (`tt0903747 S01E01`). `Toy Story 3` came back as the film, not as episode 3 of a show.

ThePirateBay+ isn't here: its address, thepiratebay-plus.strem.fun, didn't exist when checked on 2026-12-15.

All of these are **site descriptions**: a `.toml` file with no code in it. It says where the site's search is and which field or table cell is a result's name, link, size, seeders and date. VRV makes the request and reads the answer itself. They need **VRV 2026.11.30.6 or later**; older versions don't read `.toml` plugins.

## Add one to VRV

1. Open the plugin's file in the table above and download it (**Download raw file**, at the top right of the file).
2. In VRV, go to **Downloads → Search** and press **Plugins folder** (before 2026.12.21, with no plugins yet, the button is **Open the plugins folder**). It opens `%APPDATA%\VRV-REBORN\plugins`.
3. Put the file in that folder. VRV lists it within a second or two, without a restart. When it can't use a file, it says why under the search row.

Searches go out the way torrents do, over the network chosen under **Downloads → Network**. With a VPN adapter chosen there, the site sees the VPN.

To remove a plugin, delete its file from that folder.

## When a site changes

A site that changes its pages or its address stops giving results. A description is plain text, so you can open it in Notepad and fix the address or the selector. `nyaasi.toml` says where a mirror's address goes.

## Write your own

The format is at the top of [`crates/search/src/site.rs`](../crates/search/src/site.rs), with an example for a site that answers in JSON, one for a site with a results page and one for a site that finds by IMDb id. For a site that needs more than a description can say, VRV also runs Lua scripts, sandboxed: see the top of [`crates/search/src/lib.rs`](../crates/search/src/lib.rs).

## Credits

- `nekoBT.toml` uses the same search address and fields as the qBittorrent search plugin `nekoBT.py` (v1.0) by tolotp.
- `nyaasi.toml` uses the same search address and table cells as the qBittorrent search plugin `nyaasi.py` (v1.3) by Joost Bremmer.
- The files in `imdb-addons/` read the public Stremio stream answers of Torrentio, Comet and StremThru Torz, and look titles up in Stremio's Cinemeta catalog.

The descriptions in this folder are under the [GPL-3.0](https://www.gnu.org/licenses/gpl-3.0.html); VRV itself has a [licence of its own](../LICENSE).
