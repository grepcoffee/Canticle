# Security policy

## Reporting a vulnerability

Please report suspected security vulnerabilities privately through [GitHub’s private vulnerability reporting](https://github.com/grepcoffee/Canticle/security/advisories/new).

Do not open a public issue, discussion, or pull request for an unpatched vulnerability. Private reports help protect people who use Canticle while a fix is prepared.

Include enough detail for us to reproduce and assess the issue:

- the affected Canticle version, commit, or operating system;
- clear reproduction steps or a proof of concept;
- the security impact and any conditions required for exploitation; and
- logs, screenshots, or sample files that are safe to share.

Please do not include passwords, API tokens, private keys, personal data, or an unredacted Canticle library in a report.

We will acknowledge valid reports when we can, investigate them, and coordinate a fix or mitigation with the reporter. Please allow time for assessment and release before publicly disclosing the issue.

## Supported versions

Security fixes are prioritized for the latest published release and the current default development branch. Older releases may not receive backported fixes; update to the latest release before reporting an issue that may already be fixed.

Canticle is alpha software. A release may contain known rough edges, but an issue that exposes credentials, permits unintended access, or causes unsafe file or network behavior should still be reported privately.

## Scope

Examples of security-sensitive areas include:

- credential and token storage or deletion;
- Planning Center, YouVersion, AI, NDI, and other network integrations;
- imported files, downloaded updates, and generated library content; and
- filesystem access, backups, and data belonging to another user.

Reports about third-party services should be sent to the relevant service as well. Do not test against accounts, services, or data that you do not own or have explicit permission to use.

## Safe disclosure

Please avoid actions that could disrupt a church service, access another person’s data, send unsolicited traffic, or permanently modify or delete data. Stop testing once you have enough evidence to demonstrate the issue and share the minimal reproducible details privately.
