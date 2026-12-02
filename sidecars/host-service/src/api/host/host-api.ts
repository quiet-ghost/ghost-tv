import { Hono } from "hono";
import type { OwnerAccess } from "../../server/owner-access";
import { ledgerFailureResponse } from "../ledger-failure-response";

export type HostApiDependencies = {
  readonly access: Pick<OwnerAccess, "resolve" | "connectLink" | "connect">;
  /** Stops the whole service (the desktop client's Quit); runs after the response is sent. */
  readonly shutdown: () => void;
};

/** Lets the 202 reach the client before listeners close their connections. */
const shutdownDelayMs = 100;

/** Standalone-only routes: owner dashboard links, plus the public single-use connect link they point to. */
export function createHostApi(dependencies: HostApiDependencies) {
  const app = new Hono();

  app.get("/auth/connect/:code", async (context) => {
    const session = await dependencies.access.connect(context.req.param("code"));
    const headers = { "Cache-Control": "no-store", "Referrer-Policy": "no-referrer" };
    if (!session)
      return context.text(
        "This sign-in link was already used or has expired. Open the dashboard from the ghost-stream app again.",
        410,
        headers,
      );
    return context.body(null, 303, { ...headers, Location: "/", "Set-Cookie": session.cookie });
  });

  app.use("/api/host/*", async (context, next) => {
    context.header("Cache-Control", "no-store");
    const actor = await dependencies.access.resolve(context.req.raw);
    if (!actor.ok) return ledgerFailureResponse(actor.error);
    await next();
  });
  app.post("/api/host/dashboard-link", async () =>
    Response.json({ url: await dependencies.access.connectLink() }),
  );
  app.post("/api/host/shutdown", () => {
    setTimeout(dependencies.shutdown, shutdownDelayMs);
    return Response.json({ stopping: true }, { status: 202 });
  });
  return app;
}
