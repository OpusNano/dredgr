//! DonTorrent: the model of its pages and the case table in its golden, recorded against Jackett only
//! (Prowlarr never had it). The site's pages are written in the shape Jackett 0.25.103's
//! `DonTorrent.cs` reads (nothing was read from the site): the newest torrents at `ultimos`,
//! `a.text-primary` links in `#ultimos_torrents` between a date and the quality in brackets; a
//! search by `POST buscar` (`valor`, `Buscar`, `p`), the `li`s of the `#buscador` card's list (a
//! `span` holding the link and the quality's `span`) under a `p.lead` stating the total in its
//! second `b`; a movie's page with its year in `div.d-inline-block.ml-2 > p.m-1 > a` and, in the
//! `div.descargar` card, its format and size blocks and the `a.protected-download` button; a
//! series' or documentary's page with a table of episodes (number, button, date). Links are
//! from the site's root, as the site writes them. The buttons carry `data-tabla` and
//! `data-content-id`: `api_validate_pow.php` answers `generate` with the challenge
//! `dredgr<id>`, `validate` with the torrent's address when the nonce is the right one (worked
//! out beforehand, `NONCES`), and refuses anything else. Every term finds every row; the
//! torrents are fake.

use super::Tracker;

pub const TRACKER: Tracker = Tracker {
    name: "dontorrent",
    implementation: "DonTorrent",
    groups: Vec::new,
    clocked: Vec::new,
    request_headers: &[],
    preset: None,
    api_host: false,
};
