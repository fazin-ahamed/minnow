# Code signing policy

Get Minnow from [GitHub Releases](https://github.com/fazin-ahamed/minnow/releases). Read the notes for the version you download. Preview 2 includes [signed build provenance](https://github.com/fazin-ahamed/minnow/attestations/87419918) from GitHub Actions. The Windows installer has no Authenticode signature.

## Windows signing

Minnow is applying for the SignPath Foundation program. The following credit applies only to future releases explicitly marked as signed through that program.

Free code signing provided by [SignPath.io](https://about.signpath.io), certificate by [SignPath Foundation](https://signpath.org/).

## Review and approval

[Fazin Ahamed Pallikara Valappil](https://github.com/fazin-ahamed) is the maintainer, committer, reviewer and signing approver. The maintainer reviews outside contributions before merging and manually approves each SignPath signing request. Signing and repository access require multi-factor authentication.

The [installer workflow](.github/workflows/installers.yml) builds Minnow from source on GitHub Actions. Only Minnow's own executable and installer are candidates for SignPath signing. Bundled dependencies retain their own licenses and signatures.

Read the [privacy policy](PRIVACY.md) for details about peer connections, seeding and local data.
