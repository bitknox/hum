# Security

## Reporting a vulnerability

Report a vulnerability privately through GitHub's private vulnerability reporting: open the
repository's [Security tab](https://github.com/bitknox/hum/security) and choose **Report a
vulnerability**. Only you and the maintainers see the report.

Please don't open a public issue or pull request about a vulnerability before its fix is
released, and never include real cookies, tokens or API keys in a report.

## In scope

- How hum stores sign-ins: the YouTube Music cookies file, the Spotify `credentials.json`, and
  the permissions on the folders that hold them.
- The Soloist API key's path from the prompt or the Settings field to Soloist's key store.
- Downloading and updating Soloist, and starting the mpv, yt-dlp and Soloist processes.
- The local WebSocket hum uses to talk to Soloist.
- The release workflow and the checksums published beside each file.

## Out of scope

- Bugs in mpv, yt-dlp, Soloist, librespot or the services themselves. Report those upstream.
- Anything that needs someone who already runs code as your user on your machine.
