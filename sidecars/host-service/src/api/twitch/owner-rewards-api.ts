import { Hono } from "hono";
import type { LedgerActor } from "@ghost-stream/domain/ledger-profile.ts";
import { twitchRewardCommandSchema } from "@ghost-stream/domain/twitch/stream/twitch-stream-rewards.ts";
import type { OwnerRewards } from "@ghost-stream/domain/twitch/stream/twitch-stream-rewards.ts";
import { ledgerFailureResponse } from "../ledger-failure-response";

/**
 * `/api/stream/rewards`, mounted inside the owner-only stream manager: the owner's channel point rewards (`GET /`),
 * the pending queue (`GET /queue`, also in every stream snapshot as `rewards`), and changes to both
 * (`POST /actions`). Writes go one at a time and are never retried.
 */
export function createOwnerRewardsApi(rewards: OwnerRewards | null) {
  const app = new Hono<{ Variables: { actor: LedgerActor } }>();
  if (!rewards) {
    app.all("*", () =>
      ledgerFailureResponse({
        code: "storage_unavailable",
        message:
          "Channel point rewards need the standalone ghost-stream service with Twitch sign-in configured.",
      }),
    );
    return app;
  }
  app.get("/", async (context) => {
    const result = await rewards.list();
    return result.ok ? context.json(result.value) : ledgerFailureResponse(result.error);
  });
  app.get("/queue", async (context) => {
    // `fresh` reads Twitch again first; otherwise the queue EventSub keeps current.
    if (context.req.query("fresh") === "1") await rewards.resync();
    return context.json(rewards.queue());
  });
  app.post("/actions", async (context) => {
    const command = twitchRewardCommandSchema.safeParse(await context.req.json().catch(() => null));
    if (!command.success)
      return ledgerFailureResponse({
        code: "invalid_input",
        message: `Check the form: ${command.error.issues[0]?.message ?? "a field is invalid"}. Nothing was sent to Twitch.`,
      });
    const result = await rewards.act(command.data);
    return result.ok ? context.json(result.value) : ledgerFailureResponse(result.error);
  });
  return app;
}
