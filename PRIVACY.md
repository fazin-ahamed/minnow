# Minnow privacy policy

Effective December 30, 2026

Minnow is a desktop BitTorrent client. It does not require an account, send analytics or crash reports to the maintainer, or use advertising services.

## What other people can see

Opening a magnet link can contact trackers, the BitTorrent distributed hash table (DHT), and other peers to retrieve the file list before you confirm a download. Starting a transfer or restoring an active transfer on launch also makes network connections. Minnow uses the rqbit library for these connections.

Other participants can see your network address and port. They may also receive the torrent identifier (info hash), a peer identifier, transfer statistics, and the pieces you have available. Using several network connections can expose several addresses. Minnow does not hide your IP address.

Minnow uploads pieces while downloading and continues sharing completed downloads by default. Pause or remove a transfer to stop sharing it. To stop automatically at completion, enable **Limits → Stop seeding when complete**. Quit Minnow to stop all its network activity.

Peers and tracker operators are independent of Minnow. They decide what they log and how long they keep it. Tracker URLs can contain a private account passkey. Check the source before sharing a magnet link, torrent file, or diagnostic information.

## What stays on your device

Minnow stores preferences, network choices, torrent metadata, download paths and session state in your local application data so it can resume transfers. It reads interface counters, connection speeds and delays locally to manage bandwidth. It saves downloaded files in the folder you choose.

Removing a transfer leaves the downloaded files on disk. Delete those files separately if you no longer want them. To clear saved settings and session data, quit Minnow and remove its application data. Back up anything you want to keep first.

## Distribution and support

[GitHub](https://docs.github.com/en/site-policy/privacy-policies/github-general-privacy-statement) hosts releases and public issues. For questions, contact the [maintainer](https://github.com/fazin-ahamed) through [Minnow issues](https://github.com/fazin-ahamed/minnow/issues). Keep private links, addresses and file paths out of public reports.
