# Security

Please report a vulnerability privately through GitHub: the repository's **Security** tab, then
**Report a vulnerability**. Do not open a public issue for it.

OPR records only on your computer and sends nothing over the network, except on Linux when you press
Download for Cisco's OpenH264 library, which is checked against a fixed SHA-256 before use.

Only the newest release gets fixes. Known problems in older versions are in the
[published advisories](https://github.com/G26karthik/opr/security/advisories). Weaknesses in libraries that OPR
still contains, with their last day: [security-exceptions.toml](security-exceptions.toml).
