# The browser extension of Nexload

It passes downloads to the program Nexload on the same computer, through native messaging. It loads
no code from elsewhere and minifies nothing; esbuild only joins the files.

## Building

With Node.js 24 and pnpm 11, on any system:

```
pnpm install --frozen-lockfile
pnpm build
```

- `dist/firefox` is the package for addons.mozilla.org.
- `dist/chromium` comes with the program, for loading it by hand.
- `store/chromium` is for the Chrome Web Store and Microsoft Edge Add-ons.

`pnpm check` and `pnpm test` check the code.
