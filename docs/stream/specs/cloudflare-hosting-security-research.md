# Cloudflare hosting and account-security research

Research date: 2026-09-17.

## Recommendation

**Use Cloudflare Workers + Static Assets + D1, with WorkOS hosted AuthKit and Worker-managed cookie sessions.** Begin invite-only, require MFA, and retain the owner's full application-level data-administration role. Start with WorkOS-managed account email; its supported Cloudflare email-provider integration is an optional branded-sender path.

This can plausibly operate near the **existing $5/month Workers base** for a small friend group. It is not a permanent cap: retained bet history, import resource usage, existing account consumption, and optional provider products determine the bill. **Clerk Pro is the strongest ready-made React alternative at roughly $25/month extra**, or $30 combined with the Workers base before other usage/overages.

The substantial engineering work is safe hosted ingestion and identity/ownership integration. The current app is a local administrator tool and must not be published merely by adding a public hostname or login screen. Large imports need either a measured smaller launch limit or staged, atomic publication.

WorkOS-specific conditions matter: enforce exact invited-email approval in the application, implement owner-assisted lost-authenticator recovery, and do not confuse local JWT verification with immediate session revocation. Its $99 custom auth-domain add-on is avoidable with the proposed Worker-backed flow.

## Scope and evidence

- Existing Cloudflare Workers Paid subscription: $5/month base price. This is not a confirmed hard total budget.
- Audience: friends, invite-only initially, with daily manual CSV imports.
- Each person needs their own account and private ledger, including email/password login and password recovery.
- The owner retains full data-administration access, with strong authentication and auditability.
- Research covers hosting, operating costs, identity providers, tenant isolation, migration blockers, and recovery.
- Current vendor documentation and repository evidence are distinguished from workload estimates. No Cloudflare account usage or production limits were inspected.
- Local database contents were not opened. Personal database and WAL sizes are omitted; file size alone would not establish row counts or future D1 storage usage. Existing built frontend assets at research time totaled about 1.04 MB across 10 files.
- Context7 documentation retrieval was attempted but its monthly quota was exhausted; current primary vendor documentation was used instead.

## Hosting options

| Option                                       | Fit for this project                                                                                                                                                               | Main trade-off                                                                                                                                            |
| -------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Workers + Static Assets + D1**             | Best initial Cloudflare-native direction. Reuse the Vite frontend, domain logic, SQLite-compatible schema, and storage interfaces; implement a Workers entry point and D1 adapter. | Imports need bounded, concurrency-safe processing. A shared D1 database executes queries one at a time and has a 10 GB hard maximum.                      |
| **Workers + SQLite Durable Object per user** | Strong alternative when serialized per-user imports and tenant-local transactions dominate. Different users can execute on different objects.                                      | More work for object lifecycle, migrations, global administration, and export/restore. Extra request and active-duration billing.                         |
| **Cloudflare Tunnel + existing Bun server**  | Transitional hosting that retains current native SQLite behavior.                                                                                                                  | The origin machine must remain online, patched, and backed up. Tunnel does not supply application ownership checks or turn the Bun process into a Worker. |
| **Workers + external Postgres**              | Viable later if database size, cross-user reporting, or transactional requirements justify it. Hyperdrive is included on Workers Paid.                                             | Separate database bill and dialect migration; Worker upload/memory limits still apply.                                                                    |

**Preferred initial direction:** Workers Static Assets + Workers API + D1, with a managed identity provider. Use private R2 and a Queue for imports that need processing beyond a measured safe synchronous bound. Do not add KV as an authoritative session, role, or locking store: its eventual consistency is unsuitable for immediate revocation and exact coordination. [C1][C3][C10][C11]

Pages can also serve the frontend; Pages Functions use Workers billing. A single same-origin Worker with Static Assets simplifies deployment and cookie/origin handling. A separate paid Cloudflare website plan is not inherently required to run this architecture. Workers Paid and zone Free/Pro/Business plans are different products. [C1]

### Can Cloudflare Containers run the Bun app unchanged?

Containers support Bun/native Linux runtimes and larger memory allocations, and are available on Workers Paid. However, their local disk is **ephemeral**: after sleeping/restarting, the container starts with the image's fresh filesystem. The current live `ledger.sqlite` cannot safely remain the sole source of truth there. Container shutdown hooks or occasional uploads do not establish transactional durability. [C16]

An object-storage/FUSE mount should not be assumed to preserve SQLite WAL/locking/durability semantics without separate validation. A durable database redesign and hosted authentication are still needed. Containers may be useful later as bounded import processors if Worker memory becomes the deciding limitation; they are not the simple “upload this Bun server unchanged” solution. Container CPU, provisioned memory/disk time, Workers, and Durable Objects have separate usage meters. [C16]

### Monthly allowances and overages

Prices in USD, checked 2026-09-17. These are included usage allowances, not guaranteed spend caps. Existing workloads and staging consume the same account/product pools.

| Meter                    | Included                                                 | Additional usage                                  |
| ------------------------ | -------------------------------------------------------- | ------------------------------------------------- |
| Workers subscription     | Account-wide base                                        | **$5/month minimum**                              |
| Worker invocations       | 10 million/month                                         | $0.30/million                                     |
| Worker CPU               | 30 million CPU-ms/month                                  | $0.02/million CPU-ms                              |
| Static Assets            | Free/unlimited asset requests                            | Worker execution is separately billable           |
| D1 rows read             | 25 billion/month                                         | $0.001/million                                    |
| D1 rows written          | 50 million/month                                         | $1/million                                        |
| D1 storage               | 5 GB                                                     | $0.75/GB-month                                    |
| R2 Standard              | 10 GB-month; 1M Class A and 10M Class B operations/month | $0.015/GB-month; $4.50/M Class A; $0.36/M Class B |
| Queues                   | 1 million operations/month                               | $0.40/million                                     |
| Cloudflare Email Sending | 3,000 emails/month                                       | $0.35/1,000                                       |
| Workers Logs             | 20 million events/month; seven-day retention             | $0.60/million events                              |
| Turnstile Free           | Unlimited challenges/verifications                       | Free within plan configuration limits             |

Sources: Workers/Static Assets/Logs [C1][C2]; D1 [C3]; R2 [C5]; Queues [C6]; Turnstile [C7]; email [E1]. R2 has its own subscription activation and billing-unit rounding. Standard is appropriate for transient uploads; Infrequent Access has different rates, retrieval charges, and minimum retention.

Important billing details:

- D1 bills **rows scanned**, not only rows returned. Index updates, staging, deletes, and migrations add billable writes. D1 storage includes tables and indexes across the account.
- Queue messages normally incur write + read + delete operations: about three operations per successful small message. Retries add work. Put job/object references in messages, not entire CSVs.
- Keep static assets on normal asset-first serving. Running Worker code first invokes compute; the separately documented Workers Caching feature also bills cache-served requests, including cached static assets. Never use shared caching for private ledger responses. [C1][C2]
- Budget alerts notify; they **do not stop spending**. Configure CPU limits, account/user upload quotas, storage quotas, and bounded job concurrency as operational controls. [C8]
- The relevant cost for an existing subscription is `cost(existing usage + this app) - cost(existing usage)`. Do not count the entire allowance as unused without inspecting the billing dashboard.

### Will a friends-only app stay around $5?

**Plausible initially; not a permanent guarantee.** Requests and emails should be modest. Retained bet history and import processing determine the long-term answer. Daily CSV uploads do not necessarily mean daily growth of the full CSV size: deduplicated old bets should not be stored again, though parsing and reconciliation still consume resources.

Illustrative private-beta metered workload, not a benchmark or a forecast derived from user count. This assumes bounded recent/daily imports; repeated growing lifetime exports require a separate measurement:

- 20 users, one import each per day: approximately 600 import jobs/month.
- 100,000 Worker/API/job invocations, 5 million CPU-ms, 0.5 billion D1 rows read, and 5 million metered rows written per month.
- 2 GB D1 storage; 5 GB R2 storage; 10,000 small queue messages without retries; fewer than 3,000 account emails/month.
- All these assumed meters fall within included allowances: **$5 total Cloudflare base, approximately $0 incremental usage cost**, if other apps have not consumed the allowance. Identity-provider charges, domain registration, taxes, and off-account backups are separate.

Export shape materially changes work. With 20 users adding 1,000 bets/day and uploading their complete growing history daily, a single pass over those CSVs totals `20 × 1,000 × (365 × 366 / 2)` = **1.3359 billion rows in year one**. The current preview-plus-commit workflow parses twice and also rereads stored history. These are row-processing counts, not a measured CPU bill. A lifetime CSV would also exceed today's 200,000-bet file limit after roughly 200 days in that example. Do not use the small illustrative CPU assumption to promise full-history daily reimports fit unchanged.

Storage sensitivity below assumes **1,000 effective bytes per retained bet**, including amortized indexes. This is an assumption, not a measurement; auth records, initial backfill, temporary staging, and other account databases add to it.

| Friends | New bets/person/day | New bets/year | Additional stored history/year | Monthly D1 storage overage at that steady size |
| ------- | ------------------: | ------------: | -----------------------------: | ---------------------------------------------: |
| 5       |               1,000 |        1.825M |                       1.825 GB |                                             $0 |
| 10      |               1,000 |         3.65M |                        3.65 GB |                                             $0 |
| 20      |               1,000 |          7.3M |                         7.3 GB |                                    About $1.73 |
| 20      |               5,000 |         36.5M |                        36.5 GB |            About $23.63; multiple DBs required |

The last column is only the storage component once that size is retained, not a first-year average or a total application bill. At 500 versus 2,000 bytes/bet, projected storage halves versus doubles. At **10 GB per D1 database**, growth becomes an architecture boundary, not merely another overage charge. Plan headroom and shard before reaching it. [C3][C4]

A local synthetic storage check applied both existing SQL migrations to an **in-memory SQLite database** and inserted 100,000 artificial bets across 20 UUID-shaped owners, with UUID-shaped source IDs and all existing indexes. Compact synthetic game names used **530.19 incremental bytes/bet**; adding 80 characters to each game name increased this to **719.54 bytes/bet**. This gives the 1,000-byte planning assumption some grounding, but excludes populated wallet revisions, auth/audit tables, staging, fragmentation, and future indexes. It is not a D1 usage, import-memory, or Workers CPU benchmark. No private records were used.

For perspective, a 100 GB retained D1 dataset costs $71.25/month in storage overage alone and cannot fit in one D1 database. A small user count is not a sufficient cost predictor if each user imports millions of bets.

### Execution limits matter before monthly quotas

- Worker memory: **128 MB per isolate**, potentially shared across concurrent requests. More CPU allowance does not increase memory.
- HTTP CPU: **30 seconds default**, configurable to **five minutes** on Paid. I/O waiting is not CPU time.
- D1: **10 GB/database**, **100 bound parameters/query**, **30-second maximum SQL query duration**, and documented **1,000 queries per Paid Worker invocation**.
- A shared D1 primary processes SQL serially. Long imports can delay everyone, even when request counts are low.
- Paid D1 Time Travel provides **30 days of point-in-time recovery**. It is not a replacement for tested, independent backups.
- Queues deliver at least once. Jobs and chunks must be idempotent; retries must not duplicate bets or apply stale data.

Sources: [C4][C9][C12]. Current docs disagree on Queue consumer CPU maximum: Workers pricing says 15 minutes, while Queue-specific limits describe five minutes configurable CPU and 15 minutes wall time. General Workers subrequest limits also exceed still-documented D1-specific query limits. Build bounded jobs against stricter documented limits until validated in the deployed runtime.

### Durable Objects cost comparison

SQLite Durable Objects include 25B rows read, 50M rows written, and 5 GB-month storage, with the same row overage rates as D1 but **$0.20/GB-month** storage overage. They additionally include 1M DO requests and 400,000 GB-seconds of active duration; overages are $0.15/M requests and $12.50/M GB-seconds, subject to documented rounding. Storage is capped at **10 GB per object**. [C10]

This can be attractive for large aggregate storage spread across users. It is not an automatic cost win: active duration, extra administration, migration complexity, and concurrent object behavior need measurement. For a friends-only beta, choose it for its transaction/coordination fit rather than small theoretical storage savings.

## Repository findings and migration blockers

The project already has useful runtime-independent API/domain interfaces, exact monetary types, owner-scoped SQL, and member-isolation tests. The frontend and accounting logic are reusable. Hosted identity and D1 execution are not implemented.

| Finding                                                                          | Repository evidence                                                                                     | Required hosted change                                                                                                            |
| -------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------- |
| Every accepted local/tailnet request becomes admin                               | `src/server/local-access.ts:20-29`                                                                      | Replace with verified-session resolution in a separate Worker composition root. Never use the local adapter as a hosted fallback. |
| Only Ghost, Member A, Member B exist; admin has no acting-user identifier               | `src/domain/ledger-profile.ts:4-34`                                                                     | Persistent users, ledger ownership, account status, roles, and attributable actors.                                               |
| Hono API already injects storage, FX, clock, and actor resolution                | `src/api/ledger-api.ts:15-22,38-59`                                                                     | Reuse this seam for Workers bindings and authenticated principals.                                                                |
| Bun/native SQLite storage and migrations                                         | `src/storage/local-ledger.ts:1-8,59-65`; `src/storage/wallet/local-wallet.ts:1,29-38`                   | Implement D1 adapters for bets, wallets, and FX; explicit hosted migration workflow.                                              |
| Import reads current owner history and recomputes merge inside local transaction | `src/storage/local-ledger.ts:67-118`; `src/storage/wallet/local-wallet.ts:79-108`                       | Preserve concurrency, revision conflict, audit, and whole-import invariants under D1.                                             |
| Bet batches use 11 columns × 250 rows                                            | `src/storage/ledger-schema.ts:40-51`; `src/storage/local-ledger.ts:85-105`                              | 2,750 parameters exceed D1's 100-parameter limit. Redesign statement/job boundaries.                                              |
| Full-body parsing, up to 20 MiB and 200,000 bets                                 | `src/api/imports/csv-upload.ts:22-54`; `src/domain/ledger/rainbet-csv.ts:38-78`                         | Authenticate before expensive parsing; measure memory and enforce safe stream/field/row/concurrency limits.                       |
| Body-limit middleware precedes identity and can buffer unknown-length requests   | `src/api/ledger-api.ts:41-59`; installed Hono body-limit middleware                                     | Keep an ingress cap, but move expensive body consumption behind admission/auth checks.                                            |
| Wallet responses load full history; browser pagination only                      | `src/storage/wallet/local-wallet.ts:30-75`; `src/client/wallet/wallet-account.tsx:320-347,474`          | Bound and server-paginate wallet history/import metadata.                                                                         |
| No credential/session/reset/account lifecycle implementation                     | `src/api/ledger-api.ts`; `src/api/wallet/wallet-api.ts`; `src/storage/ledger-schema.ts`; `package.json` | Add provider-backed authentication and account lifecycle, not just login UI.                                                      |

**Exposure warning:** an unchanged server rejects an unfamiliar public hostname. If a public hostname is simply added to the allowlist, or a public proxy forwards through an accepted local hostname, accepted callers become administrators. Host/origin checks are not user authentication.

### Ownership and migration correctness

- **Member A owns `local-owner`; Ghost owns `ghost`.** Preserve these mappings explicitly. Ghost being the default profile does not identify the application administrator.
- Invite/registration must not claim an existing ledger by display name, email coincidence, or caller-supplied profile ID. Bind existing profiles through a trusted migration/invitation record.
- Move all seven current application tables: bets, imports, FX quotes, wallet transactions, wallet settings, wallet imports, and wallet revisions.
- Preserve integer bet units at 1/10,000, decimal-text wallets, original Unicode, exported calendar timestamps, weighted RTP, completed-only gaming totals, and provenance/audit data.
- Maintain independent identity, ledger ownership, and administrator-role mappings. Deleting and recreating an identity-provider account must not silently reclaim old data through an email match.
- Take a consistent SQLite backup before migration; copying only the live main file misses WAL changes. Rehearse export/import and reconcile counts, amounts, revisions, and owner mappings before cutover.
- D1 imports SQL; it does not directly mount the local SQLite file. Decide how Drizzle migration history maps to hosted migration tracking before applying initialization scripts. [C13]

### Import architecture is the main technical decision

The current importer preserves records absent from later files, ignores stale revisions, rejects equal-time conflicts atomically, and recomputes the merge inside its commit transaction. Preview is not a reserved plan. Wallet imports also keep immutable revision payloads.

D1 `batch()` rolls back a failing batch, but it does not make an arbitrary read → JavaScript merge → multiple independent batches one transaction. Reducing batches from 250 rows to nine is therefore insufficient by itself. [C14]

Two credible implementations:

1. **Bounded synchronous beta:** cap file size, rows, accumulated history, planned writes, and SQL statement count so the entire accepted merge plus audit can commit in one transactional batch within measured limits. Serialize all relevant owner mutations from read/plan through commit, or make the entire write/audit operation reject atomically if the owner's revision changed. A version check before a later batch is insufficient. Reject oversized work before changing live data. This deliberately reduces today's maximum accepted import size.
2. **Large-import workflow:** private upload staging, durable job state, bounded parsing/writes, retry-safe chunks, and atomic visibility of the completed merge. A concrete candidate is a staged effective retained-history generation, or a correctly resolved active-generation-plus-delta view, followed by one atomic owner-generation/pointer switch. All readers must honor that visibility model. A final “job complete” flag cannot hide chunks already written into live rows. Guard against concurrent owner changes and preserve old records absent from the new file and aggregate monetary bounds.

Persist job/checkpoint/lease state in D1; use Queues to wake processing. Add recovery for pending or expired-lease jobs when publishing fails or a message expires. A queue message alone is not durable job state: Paid queue retention tops out at 14 days. [C12]

For daily imports, prefer small recent exports when the Rainbet export workflow permits them; retain the initial-backfill path separately. Repeated full-history files still consume parsing/merge work even when every row is unchanged. Benchmark both first import and repeated daily update scenarios.

## Authentication options

All providers still require application-side ownership enforcement and administrator authorization. Auth-provider dashboards, organization roles, and paid audit products are not necessary substitutes for the application's own role and audit model.

| Option                          | Current relevant price                                                              | Security/account features                                                                      | Fit                                                                                                                                |
| ------------------------------- | ----------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------- |
| **WorkOS AuthKit**              | First **1M monthly active users free**; custom auth domain **$99/month**            | Hosted email/password, verified email, password reset, MFA, passkeys, managed account email    | Leading low-recurring-cost option with hosted UI and Worker-backed sessions. Default provider domain avoids custom-domain fee.     |
| **Clerk Pro**                   | **$25/month**, or $20/month billed annually; 50,000 monthly retained users included | Prebuilt React signup/signin/account UI, recovery, TOTP MFA, passkeys, session/device controls | Strong alternative for integrated React UX. Approximately **$30/month total** with Workers before overages.                        |
| **Better Auth on Workers + D1** | MIT library, no per-user license charge; infrastructure/email usage applies         | Email/password, verification/reset, MFA/passkey plugins                                        | Viable all-Cloudflare direction, but the project owns patching, hashing, sessions, email, recovery, and abuse operations.          |
| **Supabase Auth**               | Free: 50,000 MAU; Pro: **$25/month**, 100,000 MAU                                   | Password/reset, TOTP MFA on Free; custom SMTP required for real users                          | Viable, but introduces a separate Postgres-backed identity service alongside D1. Free projects pause after one week of inactivity. |
| **Auth0**                       | Free: 25,000 MAU; Essentials starts **$35/month at 500 MAU**                        | Mature hosted login; paid TOTP/Duo MFA; production email-provider configuration required       | Technically sound, less attractive for this budget/scale. Free production email entitlement needs confirmation.                    |

Pricing sources: [A1][A2][A3][A4]. Better Auth runtime/source references: [A5][A6]. “Monthly retained users” is Clerk's specific billing measure, not identical to MAU. Paid Auth0 entry tiers do not inherit the Free plan's 25,000-user allowance.

### WorkOS: recommended low-cost candidate

Use **hosted AuthKit with a Worker backend handling redirects and sessions**, not the React-only token flow. WorkOS documents Cloudflare Workers SDK support. Production default WorkOS domains and managed email can be used without buying the $99 custom-domain add-on. [A7][A8]

Important integration distinction: `authkit-react` requires a custom authentication API domain for its secure HttpOnly refresh-cookie mode; its documented `devMode` alternative stores refresh tokens in localStorage. That is not the proposed production design. A Worker-backed cookie flow avoids this specific dependency. [A9]

The app itself can still use its own normal custom domain. The $99 add-on concerns a branded **WorkOS authentication domain**, not serving the Rainbet Ledger frontend on your Cloudflare domain.

AuthKit includes managed password/verification/reset UI and email delivery. Password-reset email delivery must explicitly be enabled. Successful WorkOS password reset revokes WorkOS sessions; offline validation of an already-issued JWT does not automatically detect that revocation. Define and test revocation behavior in the Worker session adapter, with live session checks for privileged/sensitive operations. [A10][A11]

Production requires billing information even when AuthKit usage is free. WorkOS explicitly documents no production charge for password-only AuthKit below 1M MAU without enterprise SSO connections. Current `@workos-inc/node@10.13.0` exports a `workerd` implementation using Fetch/Web Crypto; no deployed runtime smoke test was performed here. [A15]

#### Invite-only means two checks

Disable public **Sign up** in the production authentication settings; the owner can still invite users through the dashboard/API. No organization or enterprise SSO connection is required. [A16]

**Important:** WorkOS application-wide invitations may be accepted using **any email address**. Organization invitations use exact-address matching for consumer domains but permit same-domain alternatives for corporate domains. Therefore, the app must maintain an exact approved-email invitation record and verify it before granting a ledger. Provider “invite accepted” alone is insufficient for the intended friend-only access model. Bind the approved account to its immutable WorkOS subject after acceptance. [A16]

Invitation expiry defaults to seven days and is configurable from one to 30 days; pending/accepted/expired/revoked states exist. Enforce one-time local provisioning and revocation too. Exact invited-email acceptance shortly after sending can count as email verification, so do not require a redundant separate email if the provider already reports verified status. [A17]

#### MFA and lost-authenticator recovery

For this small group, require MFA environment-wide with email/password login. Check that MFA is **required**, not merely enabled. Hosted AuthKit handles TOTP enrollment/challenges; no paid SSO or organization is necessary. If passkeys are enabled later, a user-verified passkey can satisfy both factors without a separate TOTP prompt. [A18]

Password reset works when the user still has their authenticator. A built-in logged-out lost-authenticator/recovery-code flow was **not verified** in current WorkOS product/API docs. Include owner-assisted recovery rather than promising a complete self-service lost-device flow:

1. Verify the friend through an established independent channel.
2. Block application access and explicitly revoke active sessions.
3. Remove the lost factor through the supported administrative API while leaving MFA globally required.
4. Require enrollment and verification of a replacement factor; restore access only after the recovery checks succeed.
5. Audit and notify the recovery, retaining the same immutable user/ledger IDs. Reset the password too if compromise is suspected.

The owner's recovery uses separately secured WorkOS/operator access, not the lost app session. Factor deletion does not have a documented automatic session-revocation guarantee. [A19]

WorkOS's signed-in User Security widget supports MFA reset using an elevated token based on re-verifying current email. Do not assume that this meets a stronger administrator step-up policy. Only expose factor-management capabilities with a deliberately verified recovery design. [A19]

#### Managed email or Cloudflare provider

Default `workos-mail.com` delivery is production-capable. Explicitly enable password-reset emails under email configuration and verify invitation/verification email settings. Published reset-request and verification-send rate limits coexist with adaptive deliverability controls; no fixed monthly free-email capacity was published. [A8]

WorkOS has a **native Cloudflare custom-email-provider integration**. It requires an onboarded Cloudflare sending domain and a scoped Email Sending Read/Edit token. WorkOS still handles transactional email templates/flow; its FAQ explicitly says a custom provider does **not** require buying a WorkOS custom email domain. This lets the existing Workers Paid email allowance support branded security emails without the $99 auth-domain add-on. Cloudflare Email Sending's beta/daily-quota caveats still apply. [A20][E1][E2][E3]

Costs to avoid accidentally assuming are included:

- Custom authentication domain: $99/month.
- Enterprise SSO connections: separately priced, starting at $125/connection/month. Friends using email/password do not need an enterprise SSO connection.
- WorkOS Audit Logs and Radar have separate rate cards. Application-side audit events and abuse controls still need a design.
- Managed email has adaptive deliverability/rate limits; “1M free MAU” is not an unlimited-mail promise.

Passkeys are bound to their registration domain. Choose the long-term authentication domain before enrolling users, or accept that a later domain move can require re-enrollment. Password-hash/passkey export guarantees were not verified from primary WorkOS documentation; record an exit strategy before committing long-term. [A12]

### Clerk: higher recurring price, polished application UI

Clerk Hobby supports invitations, password authentication, reset, and 50,000 monthly retained users, but **MFA and passkeys require Pro**. Do not select Hobby and assume administrator MFA is included. Pro brings the realistic baseline to approximately $30/month with Workers. [A2]

Use backend request verification with expected authorized parties and application-owned roles. In a custom reset flow, explicitly revoke other sessions. Clerk's ordinary short-lived session JWT model still has a revocation interval; a signed token alone is not proof that the session remains active. For admin step-up, require actual second-factor enrollment/proof: requesting MFA reverification can fall back to first factor if no second factor exists. [A13]

### Better Auth: viable, with higher security ownership

Current researched stable release was **1.7.5**, released 2026-09-14. Native D1 support exists; an official Drizzle adapter and Hono handler integration also fit the existing project. This is feasible without a community Cloudflare wrapper. [A5][A6]

Important findings from tagged source and current docs:

- Current password utilities have a `workerd` export using native `node:crypto.scrypt`; the old claim that scrypt cannot run on Workers is outdated.
- Default parameters are `N=16384, r=16, p=1`, approximately 32 MiB working memory, with a 64 MiB `maxmem` setting. These defaults are not one of OWASP's listed recommended parameter combinations. Select and benchmark an appropriate configuration; do not weaken hashing to fit a hosting budget.
- Workers memory is per isolate, so parallel password hashing and large imports can contend. Consider separate auth/import execution boundaries where measurement supports it.
- D1 does not provide general interactive transactions. Do not assume every signup/reset/hook/session-revocation sequence is all-or-nothing.
- Enable verified email and `revokeSessionsOnPasswordReset: true`; reset session revocation defaults to false. Disable cookie session caching initially if immediate revocation is required.
- Default in-memory rate limiting is insufficient across isolates. Direct server-side `auth.api` calls bypass client-request rate limits. Use authoritative atomic quotas and the maintained HTTP handler appropriately.
- Auth-route CSRF protection does not automatically secure this project's separate ledger routes.
- Keep security-critical hooks failure-safe. Tagged reset code consumes its token before later hashing/update/hook/revocation work; inject failures and test recovery rather than assuming an atomic reset.
- Maintainer advisories include historical MFA-cookie-cache and pre-account-hijacking flaws. The point is an ongoing patch/configuration obligation, not a claim that the current release has those patched flaws. [A14]

This is the best fit if keeping identity data and implementation under your control is a deliberate goal. It is not the default recommendation solely to save a small subscription cost.

### Cloudflare Access alternative

For invited friends, Access plus email OTP or an external IdP is a legitimate private-access option. It still needs verified JWTs and per-person application authorization. Email OTP does not satisfy the requested app-password/reset flow by itself. A Tunnel/Access deployment must not reuse the local “accepted request = admin” identity behavior. [C15]

## Account and administrator requirements

The requested access model is deliberate: users have private ledgers relative to other users; the owner can administer all records. This is **not end-to-end encryption that hides records from the service operator**. Explain administrator access clearly when inviting users.

Identity and application authorization are separate responsibilities. A login provider can verify the person signing in, but it cannot automatically stop this app from returning another person's bets. Every ledger, wallet, import, report, and administrative request must apply server-side ownership checks.

Recommended role model:

- **User:** Own ledger, imports, wallet history, exports, and account settings.
- **Administrator:** Explicit cross-user operations, account suspension/invitations, and full data administration. Administrative reads and changes are logged; destructive or high-impact actions require recent strong authentication.
- **Deployment operator:** Cloudflare/DNS/identity-provider infrastructure access. Protect this separately with hardware-backed authentication, restricted tokens, and offline recovery material.

Bootstrap the administrator through an explicit trusted mapping to an immutable identity-provider subject. Do not use “first signup becomes admin,” a browser-selected profile, or a role field accepted from a signup request. Provider dashboard membership and the app's administrator role are not interchangeable.

Keep password recovery separate from MFA recovery. Resetting a password must not remove an administrator's MFA requirement. Maintain a documented lost-device/lost-mailbox recovery process and test it before onboarding friends.

### Complete account lifecycle

The implementation must cover the whole lifecycle, not only successful sign-in:

1. **Invitation:** an authenticated administrator invites a specific email address. Invitation is revocable, expires, and is redeemed once. The backend verifies that the authenticated, verified identity matches the invitation before allocating or linking a ledger. Bypassing the React signup screen must not bypass invitation policy.
2. **Registration:** the identity provider collects the user's own new app password and verifies email. Only the trusted backend assigns member role, account status, and ledger ownership. Do not collect Rainbet credentials or reuse them for this application.
3. **Login:** use the provider's supported hosted authorization flow with state validation, PKCE where supported, and exact redirect allowlists. A Worker backend exchanges the code and establishes the app session. A partially completed MFA challenge never grants API access.
4. **Session:** issue a Secure, HttpOnly, host-only cookie with an appropriate SameSite setting. For a custom app session, use a `__Host-` prefix, `Path=/`, and no Domain attribute. Keep passwords and refresh/session bearer tokens out of browser localStorage. Rotate and revoke sessions through the supported implementation.
5. **Ordinary use:** resolve the authenticated subject to current server-owned account status, role, and ledger scope on every protected request. Treat browser profile IDs and object IDs as selectors requiring authorization, not proof of access.
6. **Forgot password:** use generic account-existence responses, throttled issuance, fixed trusted HTTPS reset URLs, short-lived single-use recovery tokens/codes, and a tested email-delivery path. Token redemption must resist replay and concurrent use. Mere GET link scanning must not complete a reset.
7. **Reset completion:** change the password, invalidate relevant sessions/recovery material, notify the user, and require a fresh completed login. Preserve enrolled MFA. Test how the Worker rejects previously issued tokens rather than relying only on a provider's session-revocation statement.
8. **Security changes:** email/MFA/password changes require recent appropriate reauthentication; verify a new email before adopting it and notify the old address. Account suspension and compromise response must stop active sessions and pending jobs under the defined revocation model.
9. **Recovery:** provide a documented lost-mailbox/lost-factor path. Recovery cannot be “ask admin to remove MFA based only on the same compromised mailbox.” Protect the last administrator and maintain separate infrastructure recovery access.
10. **Exit:** supply a complete owner-scoped export and a documented deletion process covering live history, wallet revisions, uploads, jobs, and retained backups.

OWASP password-reset/session guidance and NIST password guidance inform these requirements. They are acceptance criteria for the chosen integration, not claims that every provider default already meets them. [S1][S2][S3]

### Administrator controls for full data administration

Full data access is the owner's requested role. Keep it deliberate and attributable:

- Require MFA before entering administrator capabilities. Prefer phishing-resistant passkeys/security keys where supported; TOTP is a practical baseline but is not phishing-resistant.
- Require recent reauthentication for role changes, exports, deletions, account recovery, and other high-impact actions. “MFA enrolled” and “session recently created” are not equivalent to recent second-factor proof.
- Keep ordinary own-ledger use distinguishable from cross-user administration. Show the target person clearly and audit privileged reads, exports, imports, edits, and deletions.
- Audit records identify the acting user, target owner/object, action, result, time, and request/job correlation. Existing CSV-import summaries cannot replace this audit trail.
- Use application-owned roles, not user-editable metadata or a provider organization-admin label alone. Never let a request supply its own administrator status.
- Preserve a working last-administrator recovery path. App account administration does not require granting friends Cloudflare, database, DNS, or deployment access.
- Secure the Cloudflare account, identity-provider dashboard, and administrator mailbox with strong MFA, restricted operator access, narrowly scoped deployment credentials, and offline recovery material.

### Protect each person's financial history

- **Tenant isolation:** D1 does not provide PostgreSQL-style application-user row-level security. Every relevant query/join/object lookup must be owner-scoped behind the authorized storage seam. Parameterized SQL protects values; it does not fix an omitted ownership predicate.
- **CSRF/origin:** secure all cookie-authenticated mutation routes, including multipart imports and logout. Provider auth middleware does not automatically protect ledger endpoints. Use exact-origin validation and maintained CSRF protection, handle missing/null Origin deliberately, and avoid state-changing GETs.
- **Browser policy:** same-origin UI/API; no unnecessary credentialed cross-origin access. Add tested CSP/frame restrictions, `nosniff`, HTTPS/HSTS, and suitable referrer policy. Retain API `Cache-Control: no-store`; protect alternate deployment/preview URLs too.
- **Encryption:** D1 encrypts data at rest and in transit. This does not prevent a compromised authorized Worker, operator account, or administrator session from reading rows. [S4]
- **Private files:** keep CSV staging and exports in private R2 buckets, accessed through owner-checked Worker routes by default. An opaque object key alone is not permission. If presigned GET/PUT URLs are needed, treat them as reusable bearer capabilities until expiry: authorize before minting, tightly scope them, keep lifetimes short, and never log them. Clean up abandoned artifacts. [S11]
- **Abuse controls:** limit login/MFA/reset attempts and email sends by account/identifier and network, plus service-wide budgets. Enforce import/storage/concurrency quotas per user. Cloudflare's edge rate limiter is approximate and per location; strict global quotas require authoritative atomic state. [S5]
- **Bot defense:** Turnstile is a supplement, not authentication or a quota system. Verify challenges server-side and check expected hostname/action; tokens expire after five minutes and are single-use. [S6]
- **Logging:** redact credentials, cookies, reset links, CSV bodies, and financial values. Cloudflare invocation logs can include URLs, so query-string reset tokens require platform-log scrutiny too. Keep durable app audit events separate from sampled seven-day request logs. [S7]
- **Consistency:** use primary/authoritative reads for sessions, role changes, account suspension, and security-sensitive decisions. D1 read-replication bookmarks provide sequential consistency, not guaranteed awareness of another device's later revocation. D1 consistency sessions are unrelated to user login sessions. [S8]
- **Privacy:** disclose full administrator access and retention clearly. A secure operator-assisted export/deletion process is sufficient for a beta if tested; automation can follow.

### Backup, deletion, and incident recovery

On D1's production storage backend, Paid Time Travel is always on, preserves 30 days of history, and adds no separate history/restore charge. Confirm the provisioned database backend and recovery behavior in the deployment drill. **Restore replaces the whole database**, affecting all tenants in it. It is not a per-user undo feature. [S9]

Maintain restricted encrypted exports in a separate account/provider with separately protected recovery credentials, defined retention, and a tested restore procedure. R2 in the same Cloudflare account can extend retention but is not independent protection against account takeover/deletion. A practical beta can target daily independent backups; actual recovery-point/recovery-time commitments should follow a restore drill.

Before reopening a restored application:

- Reconcile owners, exact financial totals, import audit, and wallet revisions.
- Invalidate restored auth/session/recovery material where applicable.
- Reapply account bans, administrator-role changes, and deletion decisions from a separate durable record.
- Prevent queued jobs from recreating deleted data.

Separating managed identity from ledger storage reduces the chance that a ledger restore rolls passwords/sessions backward, but local role/status/ownership records still need reconciliation. Explain backup expiry separately from immediate live-account deletion.

### Dependency audit observation

The security research agent queried OSV for 334 distinct npm package/version pairs from `bun.lock`. One advisory matched transitive `esbuild@0.18.20` under the Drizzle tooling chain: **GHSA-67mh-4wv8-2f99**, a development-server cross-origin response exposure fixed in 0.25.0. Exploitability through this project's scripts was not established; it is not evidence of a deployed Worker vulnerability. Update through a compatible tested tooling change and rescan after adding auth/Workers dependencies. No other matches is not a guarantee against unknown vulnerabilities. [S10]

## Verification and rollout gates

Recommended order:

1. **Synthetic Worker/D1 feasibility slice.** Implement the hosted runtime/storage seam in a disposable environment; measure small/daily/backfill imports, reports, wallet pagination, CPU, memory, D1 rows and size. Choose bounded synchronous versus staged import design from evidence.
2. **Identity and owner binding.** Configure invite-only managed auth; establish immutable subject → user → ledger mappings; bootstrap the owner's full admin role; implement cookie/session/CSRF boundaries and recovery.
3. **Import integrity and controls.** Implement the chosen transactional job model, quotas, concurrency, retries, cleanup, and owner-scoped status/export access. Preserve current accounting semantics.
4. **Security/recovery verification.** Exercise synthetic users through the actual Worker/auth/D1 boundaries; test backup restoration, email delivery/failure, session revocation, and admin recovery.
5. **Authorized migration and limited launch.** Rehearse all-table migration and reconciliation, obtain approval before uploading private history, invite a small first group, then monitor real usage before increasing limits.

Minimum meaningful acceptance tests:

| Area               | Required proof                                                                                                                                                                       |
| ------------------ | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| Tenant isolation   | User A cannot read, import into, edit, export, delete, or inspect jobs/objects belonging to B, including with identical Rainbet source IDs and tampered selectors.                   |
| Invitations/admin  | Uninvited callback/direct API access fails; invite replay or wrong-email redemption fails; no signup self-promotion or legacy-name claiming; last-admin handling works.              |
| Sessions/reset     | Expired/replayed reset tokens fail; password reset, logout, suspension, and compromise response reject old sessions as designed; incomplete MFA has no ledger access.                |
| Browser boundary   | Hostile/sibling/null origins, CSRF multipart submissions, redirect manipulation, alternate endpoints, and private cache mixing are rejected.                                         |
| Concurrent imports | Stale preview, newer/older/equal-time conflicts, mid-job failure, timeout-after-commit, and queue redelivery preserve atomic visible history and correct audit.                      |
| Resource bounds    | Oversized/quote-heavy CSVs, long numeric fields, concurrent hashing/imports, growing history, and repeated previews stay within measured bounds or reject before mutation.           |
| Recovery/privacy   | Full export/deletion includes wallet revisions and artifacts; logs contain no secrets/financial payloads; restoring cannot resurrect valid sessions or silently undo bans/deletions. |
| Accounting         | Exact units, completed-only PnL/RTP, deduplication, Unicode, exported clock, FX semantics, wallet provenance, and Member A's legacy mapping survive migration.                           |

Existing member-isolation tests use injected trusted actors. They are valuable but do not verify real login, session, MFA, or D1 behavior. Existing domain/storage tests and browser smoke should remain regression checks; add workerd/D1 and real auth-boundary coverage where the migration introduces new behavior.

## Remaining decision inputs

- Number of friends, largest initial CSV, new bets/person/day, and desired retained-history period.
- Actual remaining account-wide Cloudflare allowances and account-specific email quotas.
- WorkOS hosted-domain/recovery trade-offs versus Clerk's additional subscription.
- Benchmarked import bounds and whether current maximum upload size must be retained at launch.
- Confirmed auth/provider account settings, invitation behavior, password/MFA recovery UX, and email delivery to actual recipients.
- Data location/retention needs for the invited group, plus a chosen independent backup destination.

These do not block the feasibility conclusion. They do block promising a permanent $5 total bill or calling the existing application production-ready.

This document is research and a set of launch acceptance outcomes, not a frozen implementation specification. Provider settings, import visibility/transaction model, session-revocation bounds, and backup destination must be selected and verified in the feasibility work before a reliable implementation estimate.

## Transactional email findings

Cloudflare Email Sending now supports arbitrary recipients after sending-domain onboarding, rather than only pre-verified routing destinations. The product remains beta. Workers Paid includes **3,000 outbound emails per account per billing month**, then **$0.35 per 1,000 emails**. This can cover invitations, email verification, password resets, and security notifications for a small friends-only app without another email subscription. [E1][E2]

The included monthly allowance is not a promise of unrestricted daily delivery. New accounts receive a conservative, account-specific daily quota. Domain onboarding requires Cloudflare DNS; sending-domain setup creates authentication and bounce records. Verify the actual account quota and test real inbox delivery before depending on it for recovery. Sending and inbound routing are separate features; outbound sending does not require replacing an existing mailbox provider's root MX records. [E3][E4]

Operational requirements:

1. Use a dedicated transactional sending subdomain with SPF, DKIM, and DMARC configured correctly.
2. Use one recipient per account-security message. Do not include financial history, passwords, or full ledger exports in email.
3. Monitor accepted, delivered, suppressed, bounced, and failed states. API acceptance does not prove inbox delivery. Respect suppression lists rather than retrying permanent failures. [E5]
4. Bound resend frequency and total email spending. A reset endpoint must not become an email-bombing mechanism.
5. Disable **Email preview** on the authentication-mail domain when unnecessary. New sending domains enable it automatically; message bodies, including active reset links, can otherwise be previewed for about seven days. Restrict dashboard access regardless. [E6]
6. Keep delivery failures observable internally while public reset responses preserve account-existence privacy. Provide a recovery path for mailbox loss that cannot silently bypass administrator MFA.

### Email alternatives

- **Identity-provider delivery:** Prefer the managed identity provider's supported transactional delivery when included. Confirm production availability, sender branding, limits, and recovery-message behavior for the selected tier.
- **Amazon SES:** A mature usage-priced fallback, with more setup. Current default Essentials pricing for new account/region combinations is $0.16 per 1,000 emails; optional à-la-carte outbound pricing remains $0.10 per 1,000, plus applicable data/add-on charges. New accounts start in a sandbox: verified recipients only, 200 messages per 24 hours, and one message per second. Production access must be approved. Do not budget from obsolete free-tier assumptions. [E7][E8]
- **Resend:** Free quota is 3,000 emails/month and 100/day. However, its acceptable-use policy explicitly lists “Gambling services or products” under prohibited sending content. This app is a history tracker, not a betting operator, but that distinction should be confirmed with Resend before relying on it. It is not the default recommendation here. [E9][E10]

## Cloudflare hosting sources

All sources below retrieved 2026-09-17.

- [C1] [Workers pricing, product pools, and zone-plan distinction](https://developers.cloudflare.com/workers/platform/pricing/).
- [C2] [Static Assets billing](https://developers.cloudflare.com/workers/static-assets/billing-and-limitations/).
- [C3] [D1 pricing and row accounting](https://developers.cloudflare.com/d1/platform/pricing/).
- [C4] [D1 limits and single-threaded execution](https://developers.cloudflare.com/d1/platform/limits/).
- [C5] [R2 pricing](https://developers.cloudflare.com/r2/pricing/).
- [C6] [Queues pricing](https://developers.cloudflare.com/queues/platform/pricing/).
- [C7] [Turnstile plans](https://developers.cloudflare.com/turnstile/plans/).
- [C8] [Budget alerts do not cap spending](https://developers.cloudflare.com/billing/manage/budget-alerts/).
- [C9] [Workers limits](https://developers.cloudflare.com/workers/platform/limits/).
- [C10] [Durable Objects pricing](https://developers.cloudflare.com/durable-objects/platform/pricing/) and [limits](https://developers.cloudflare.com/durable-objects/platform/limits/).
- [C11] [KV consistency](https://developers.cloudflare.com/kv/concepts/how-kv-works/).
- [C12] [Queue delivery guarantees](https://developers.cloudflare.com/queues/reference/delivery-guarantees/) and [limits](https://developers.cloudflare.com/queues/platform/limits/).
- [C13] [D1 import/export](https://developers.cloudflare.com/d1/best-practices/import-export-data/) and [migrations](https://developers.cloudflare.com/d1/reference/migrations/).
- [C14] [D1 transactional batch API](https://developers.cloudflare.com/d1/worker-api/d1-database/#batch).
- [C15] [Access JWT validation](https://developers.cloudflare.com/cloudflare-one/access-controls/applications/http-apps/authorization-cookie/validating-json/).
- [C16] [Cloudflare Containers](https://developers.cloudflare.com/containers/), [ephemeral disk lifecycle](https://developers.cloudflare.com/containers/concepts/architecture/#persistent-disk), and [pricing](https://developers.cloudflare.com/containers/platform/pricing/).

## Authentication sources

All sources below retrieved 2026-09-17. Features and prices can change independently.

- [A1] [WorkOS pricing](https://workos.com/pricing).
- [A2] [Clerk pricing and MFA/passkey gates](https://clerk.com/pricing).
- [A3] [Supabase pricing](https://supabase.com/pricing) and [production SMTP requirements](https://supabase.com/docs/guides/auth/auth-smtp).
- [A4] [Auth0 pricing](https://auth0.com/pricing) and [production email](https://auth0.com/docs/customize/email/smtp-email-providers).
- [A5] [Better Auth 1.7.5 release](https://github.com/better-auth/better-auth/releases/tag/v1.7.5), [D1 support](https://better-auth.com/blog/1-5#cloudflare-d1-support), and [Drizzle adapter](https://better-auth.com/docs/adapters/drizzle).
- [A6] [Better Auth Hono integration](https://better-auth.com/docs/integrations/hono), [workerd password export](https://github.com/better-auth/utils/blob/v0.4.2/package.json), and [native scrypt implementation](https://github.com/better-auth/utils/blob/v0.4.2/src/password.node.ts).
- [A7] [WorkOS Workers support](https://workos.com/changelog/cloudflare-workers-edge-support).
- [A8] [AuthKit hosted UI](https://workos.com/docs/authkit/hosted-ui), [server integration](https://workos.com/docs/authkit/vanilla/nodejs), and [managed email](https://workos.com/docs/email).
- [A9] [AuthKit React integration and custom-domain requirement](https://workos.com/docs/authkit/react).
- [A10] [WorkOS password reset](https://workos.com/docs/reference/authkit/password-reset).
- [A11] [WorkOS sessions](https://workos.com/docs/authkit/sessions) and [session APIs](https://workos.com/docs/reference/authkit/session).
- [A12] [WorkOS passkeys/domain binding](https://workos.com/docs/authkit/passkeys).
- [A13] [Clerk request authentication](https://clerk.com/docs/reference/backend/authenticate-request), [reset flow](https://clerk.com/docs/guides/development/custom-flows/authentication/forgot-password), and [reverification](https://clerk.com/docs/guides/secure/reverification).
- [A14] [Better Auth password/reset settings](https://better-auth.com/docs/authentication/email-password), [sessions](https://better-auth.com/docs/concepts/session-management), [rate limiting](https://better-auth.com/docs/concepts/rate-limit), [tagged reset implementation](https://github.com/better-auth/better-auth/blob/v1.7.5/packages/better-auth/src/api/routes/password.ts), and [maintainer security advisories](https://github.com/better-auth/better-auth/security/advisories).
- [A15] [WorkOS production environments and billing](https://workos.com/docs/authkit/environments), [tagged SDK exports](https://github.com/workos/workos-node/blob/v10.13.0/package.json), and [Worker implementation](https://github.com/workos/workos-node/blob/v10.13.0/src/index.worker.ts).
- [A16] [WorkOS invite-only setup](https://workos.com/docs/authkit/invite-only-signup) and [invitation email-address acceptance rules](https://workos.com/docs/authkit/invitations).
- [A17] [WorkOS invitation API](https://workos.com/docs/reference/authkit/invitation) and [email verification](https://workos.com/docs/authkit/email-verification).
- [A18] [WorkOS MFA](https://workos.com/docs/authkit/mfa), [required/enabled settings](https://workos.com/docs/widgets-api/authentication/authentication-settings), and [passkey MFA behavior](https://workos.com/docs/authkit/passkeys).
- [A19] [WorkOS factor APIs](https://workos.com/docs/reference/authkit/mfa), [factor deletion](https://workos.com/docs/reference/mfa/factor/delete), [User Security widget](https://workos.com/docs/widgets/user-security), and [widget MFA-reset operation](https://workos.com/docs/widgets-api/authentication/remove-mfa-factor).
- [A20] [WorkOS Cloudflare email-provider integration and custom-domain FAQ](https://workos.com/docs/authkit/custom-email-providers#cloudflare).

## Email sources

All sources below retrieved 2026-09-17.

- [E1] [Cloudflare Email Service pricing](https://developers.cloudflare.com/email-service/platform/pricing/).
- [E2] [Cloudflare Email Service overview and beta status](https://developers.cloudflare.com/email-service/).
- [E3] [Cloudflare Email Service limits](https://developers.cloudflare.com/email-service/platform/limits/).
- [E4] [Sending-domain configuration](https://developers.cloudflare.com/email-service/configuration/domains/).
- [E5] [Cloudflare email deliverability](https://developers.cloudflare.com/email-service/concepts/deliverability/) and [delivery logs](https://developers.cloudflare.com/email-service/observability/logs/).
- [E6] [Email preview defaults and retention](https://developers.cloudflare.com/email-service/configuration/domains/#email-preview).
- [E7] [Amazon SES pricing](https://aws.amazon.com/ses/pricing/).
- [E8] [Amazon SES production access](https://docs.aws.amazon.com/ses/latest/dg/request-production-access.html).
- [E9] [Resend quotas and limits](https://resend.com/docs/knowledge-base/account-quotas-and-limits).
- [E10] [Resend acceptable-use policy](https://resend.com/legal/acceptable-use).

## Security sources

All sources below retrieved 2026-09-17.

- [S1] [OWASP Forgot Password Cheat Sheet](https://cheatsheetseries.owasp.org/cheatsheets/Forgot_Password_Cheat_Sheet.html).
- [S2] [OWASP Session Management](https://cheatsheetseries.owasp.org/cheatsheets/Session_Management_Cheat_Sheet.html), [Authorization](https://cheatsheetseries.owasp.org/cheatsheets/Authorization_Cheat_Sheet.html), and [CSRF prevention](https://cheatsheetseries.owasp.org/cheatsheets/Cross-Site_Request_Forgery_Prevention_Cheat_Sheet.html).
- [S3] [NIST SP 800-63B-4 password guidance](https://pages.nist.gov/800-63-4/sp800-63b.html#passwordver) and [OWASP Password Storage](https://cheatsheetseries.owasp.org/cheatsheets/Password_Storage_Cheat_Sheet.html).
- [S4] [D1 encryption and data security](https://developers.cloudflare.com/d1/reference/data-security/).
- [S5] [Workers rate-limiter locality and accuracy](https://developers.cloudflare.com/workers/runtime-apis/bindings/rate-limit/).
- [S6] [Turnstile server-side validation](https://developers.cloudflare.com/turnstile/get-started/server-side-validation/).
- [S7] [Workers Logs](https://developers.cloudflare.com/workers/observability/logs/workers-logs/).
- [S8] [D1 read replication and consistency](https://developers.cloudflare.com/d1/best-practices/read-replication/).
- [S9] [D1 Time Travel and backups](https://developers.cloudflare.com/d1/reference/time-travel/).
- [S10] [esbuild development-server advisory](https://github.com/evanw/esbuild/security/advisories/GHSA-67mh-4wv8-2f99).
- [S11] [R2 presigned URLs and bearer access](https://developers.cloudflare.com/r2/api/s3/presigned-urls/).
