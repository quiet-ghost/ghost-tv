// ghosttv.quietghost.dev answers with a permanent redirect to ghost-tv.quietghost.dev, the
// canonical address, keeping the path and query. See apps/site/README.md.
const CANONICAL_ORIGIN = "https://ghost-tv.quietghost.dev";

export default {
  fetch(request: Request): Response {
    const { pathname, search } = new URL(request.url);
    return new Response(null, {
      status: 301,
      headers: {
        Location: `${CANONICAL_ORIGIN}${pathname}${search}`,
        "Cache-Control": "public, max-age=86400",
      },
    });
  },
};
