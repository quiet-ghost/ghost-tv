# Website

The source of [ghost-tv.quietghost.dev](https://ghost-tv.quietghost.dev): a static page served by
Cloudflare.

```sh
cd apps/site
npx wrangler dev    # preview at http://localhost:8787
```

Pushes to `master` that change this folder deploy it.

[ghosttv.quietghost.dev](https://ghosttv.quietghost.dev) 301s to ghost-tv.quietghost.dev, path and query kept: a separate tiny Worker in [redirect/](redirect/), deployed alongside.

The design, and how the page, fonts and icons are put together: [docs/design/website.md](../../docs/design/website.md).
