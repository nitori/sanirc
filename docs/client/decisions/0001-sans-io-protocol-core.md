# ADR 0001: Sans-IO protocol core

- **Status:** Proposed
- **Date:** 2026-11-25

## Context

The IRC protocol logic covers message parsing, CAP/SASL negotiation, registration, state tracking, and
timers such as ping timeout, lag checks, reconnect backoff, the send-queue throttle and ISON polling.
Implementations often tie this logic directly to sockets and an async runtime. That makes it hard to test,
hard to fuzz, and locked to one runtime.

Our constraints:

- GPUI has its own executor. Tying the protocol to a particular async runtime like tokio means bridging
  between runtimes.
- We want to test the protocol by replaying recorded server traffic and asserting on state and events,
  deterministically, including timer behaviour.
- The parser handles untrusted bytes and should be fuzzed.
- The message layer might later be reused for other IRC software, e.g. a bot, a bouncer, or a server that
  requires UTF-8.

## Decision

The protocol core is **sans-IO**. It never touches sockets, DNS, TLS, the clock or a runtime. It is a pure
state machine driven by its caller:

- **Inputs:** received bytes, or framed lines; the current time (`Instant`); user intents (send message,
  join, …); and transport events (connected, TLS established, closed, error).
- **Outputs:** bytes to write, events for the UI or plugins (state changes and text events), and
  "wake me at instant T" deadlines.
- A thin **driver** owns the actual socket, TLS, timers and executor integration. It feeds the core and
  carries out its outputs. Swapping the driver, e.g. a tokio-based one for a headless bot or a test driver with a
  fake clock, requires no change to the core.

### Layering, with an eye on reuse

1. **Message layer (role-neutral):** byte framing and line normalisation; parsing and serialising on raw
   bytes (see [connection — wire format](../protocol/connection.md#wire-format-bytes-not-text)); tag
   escaping; casemapping; ISUPPORT and CAP value types; numerics; mode-string parsing driven by CHANMODES/PREFIX.
   This layer has **no client assumptions**, so a future server can reuse it unchanged.
2. **Client state machine:** registration, CAP/SASL negotiation, connection state, channel and user tracking,
   timers expressed as deadlines, and the outgoing throttle.
3. **Application:** buffers, routing, text events, settings, logging and plugins. These consume layer-2 events.

## Consequences

**Positive**
- The core can be tested without network or UI. Recorded server sessions become regression tests.
- Time is an input, so timers are deterministic in tests.
- The parser is easy to fuzz.
- The core is runtime-agnostic. It works with GPUI's executor and with tokio or smol elsewhere.
- Layer 1 can be shared with a future server project.

**Negative**
- More plumbing up front: an explicit output/event queue and a driver loop.
- Async conveniences such as `await`-ing a reply inside the protocol logic are not available. Request/response
  flows like SASL or WHOIS correlation must be explicit state.

## Notes

These docs otherwise avoid prescribing code structure. This decision is recorded because it shapes the
protocol requirements (time as input, byte-level parsing) and the test strategy.
