import * as Context from "effect/Context";
import * as Effect from "effect/Effect";
import * as Exit from "effect/Exit";
import * as Layer from "effect/Layer";
import * as Option from "effect/Option";
import * as Tracer from "effect/Tracer";
import { Telemetry, type SentryApi, type SentrySpan } from "./telemetry.js";

/**
 * Effect spans as Sentry spans, once Sentry is attached (reports on). A request's root span is
 * one Sentry span (op `worker.request`); the spans inside it aren't sent (the free plan's span
 * quota is small), but while a fiber runs inside any of them the request's span is Sentry's
 * active one, so Sentry's own HTTP spans nest under it. Only the request's name and outcome
 * reach Sentry, never attributes. Without Sentry, Effect's own tracer stays.
 */
class InRequestSpan extends Tracer.NativeSpan {
  constructor(
    options: ConstructorParameters<typeof Tracer.NativeSpan>[0],
    /** The Sentry span of the request this span is part of. */
    readonly request: SentrySpan,
  ) {
    super(options);
  }
}

/** A request's root span: it ends the request's Sentry span, failed if the request failed. */
class RequestSpan extends InRequestSpan {
  override end(endTime: bigint, exit: Exit.Exit<unknown, unknown>): void {
    super.end(endTime, exit);
    if (Exit.isFailure(exit)) this.request.setStatus({ code: 2, message: "internal_error" });
    this.request.end();
  }
}

const EVALUATE = "~effect/Effect/evaluate";

function sentryTracer(sentry: SentryApi): Tracer.Tracer {
  return Tracer.make({
    span(options) {
      const parent = Option.getOrUndefined(options.parent);
      return parent instanceof InRequestSpan
        ? new InRequestSpan(options, parent.request)
        // Each request is a trace of its own, sampled on its own (1 in 10 or 1 in 50).
        : new RequestSpan(options, sentry.startNewTrace(() =>
          sentry.startInactiveSpan({ name: options.name, op: "worker.request", parentSpan: null })));
    },
    context(primitive, fiber) {
      const span = Context.getOrUndefined(fiber.context, Tracer.ParentSpan);
      return span instanceof InRequestSpan
        ? sentry.withActiveSpan(span.request, () => primitive[EVALUATE](fiber))
        : primitive[EVALUATE](fiber);
    },
  });
}

export const WorkerTracing = {
  /** Sentry's tracer when reports are on; nothing otherwise. */
  layer: Layer.unwrap(Effect.sync(() => {
    const sentry = Telemetry.sentry();
    return sentry === null ? Layer.empty : Layer.succeed(Tracer.Tracer, sentryTracer(sentry));
  })),
} as const;
