# Website

The source of [ghost-tv.quietghost.dev](https://ghost-tv.quietghost.dev): a static page served by
Cloudflare.

```sh
cd apps/site
npx wrangler dev    # preview at http://localhost:8787
```

Pushes to `master` that change this folder deploy it, and so does each release.

`public/release.json` (the download table) is made by the deploy from the latest published release
(`scripts/release/site.ts`, docs/releasing.md "The site's downloads"). The committed file is the
"no release yet" placeholder, for local previews; don't commit a release into it.

[ghosttv.quietghost.dev](https://ghosttv.quietghost.dev) 301s to ghost-tv.quietghost.dev, path and query kept: a separate tiny Worker in [redirect/](redirect/), deployed alongside.

The design, and how the page, fonts and icons are put together: [docs/design/website.md](../../docs/design/website.md).
