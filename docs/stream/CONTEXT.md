# Rainbet and streaming operations

Shared language for the existing Ledger and the planned unified streaming platform. A definition does not imply that a planned feature is implemented.

## Identity and ownership

**Actor**:
A person authenticated to the application through a verified identity. A viewer who triggers an event is not automatically an application actor or an execution authority.
_Avoid_: Selected profile, triggering viewer

**StreamerWorkspace**:
A broadcaster's shared operational environment and its resources. It is distinct from a financial report workspace and a personal chat layout.
_Avoid_: Workspace without a qualifier, chat workspace, ledger summary

**Membership**:
An actor's current relationship with a StreamerWorkspace. Membership alone does not grant every tool, financial resource, or native device capability.

**ToolGrant**:
Permission for specified operations on scoped workspace resources. It does not replace a provider's own role or OAuth-scope requirements.

**LedgerOwner**:
The owner of financial history and related reporting resources. Ownership is independent of streaming workspace membership.
_Avoid_: Workspace owner when referring to financial records

**HostService**:
The local service of one install. It owns that install's owner data and shared streaming tools, and serves paired members while hosting. See [standalone host](specs/standalone-host.md).
_Avoid_: Cloud backend, shared server

**Owner**:
The single Twitch identity that bootstrapped an install. It is that HostService's LedgerOwner and holds every ToolGrant implicitly.

**Member**:
A Twitch identity paired to another install's HostService, with an explicit ToolGrant set. Twitch moderation is never a ToolGrant; it comes from the member's own Twitch role and token.

**Invite**:
A single-use, expiring pairing code naming the grants to bind. It becomes a Membership only after the invitee proves a verified Twitch identity.

**DesktopDevice**:
An installation with its own local-integration policy and identity. Its HostService serves other devices only through paired sessions.

**DesktopExecutor**:
The component on a paired device that performs permitted local integration effects. It does not own shared application state or authorize arbitrary moderator code.
_Avoid_: Local backend, streamer server

## Automation

**AutomationDefinition**:
A versioned declaration of a trigger, conditions and steps. It describes work but is not an execution or a grant of authority.
_Avoid_: Run, script

**AutomationRun**:
One admitted execution of a specific published AutomationDefinition version with its input and step outcomes. A run is distinct from its triggering event and from any external effect attempt.
_Avoid_: Event, action

**AutomationPrincipal**:
The scoped authority under which a published automation is evaluated and dispatched. It is distinct from the initiating member, triggering viewer, collector account and provider account executing an action.
_Avoid_: Broadcaster identity, moderator identity

**AutomationAction**:
A typed operation offered by an owning feature or integration. A script proposal for an action is not authorization to perform it.
_Avoid_: Raw API request, native command string

**StepReceipt**:
The recorded outcome of one automation step or effect attempt, including a genuinely uncertain outcome. It is not proof that a missing external response means failure.

**SourceEvent**:
A parsed observation with its source identity, order and relevant scope. Receiving it provides causation, not execution permission.

## Presentation

**WidgetInstance**:
A configured visual resource with an authorized render projection. Its public source is not an application session or a command channel.

**PlaybackAttempt**:
One attempt to present an alert on a selected output. It is separate from the source event and the durable alert record.
