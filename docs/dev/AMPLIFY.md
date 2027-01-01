# The website on AWS Amplify Hosting

Nothing here has been run against AWS. The repository holds what Amplify needs; the steps below are for the owner.
Tried on one Windows computer on 1 January 2027: the command of `amplify.yml` with Amplify's variables set, and the pages and both films in Chrome behind a local server that sends
the headers of `customHttp.yml`, without a Content-Security-Policy error. Not tried: Amplify's own build image and how it applies the rules.
GitHub Pages (`sh site/publish.sh`) stays as it is, as the fallback.

## Decide first: which Amplify

AWS now calls [a new product "Amplify"](https://docs.aws.amazon.com/amplify/latest/userguide/welcome.html), with flat plans, and
recommends it for new apps. [Amplify Hosting](https://docs.aws.amazon.com/amplify/hosting/userguide/welcome.html) is the earlier one,
paid by use. This repository is prepared for **Amplify Hosting**: it reads `amplify.yml` and `customHttp.yml`, while the new product's
documentation says custom response headers can't be set outside a server framework.

| | Amplify Hosting (prepared here) | New Amplify, Basic plan |
|---|---|---|
| Price | $0.01 a build minute, $0.15 a GB served, $0.023 a GB-month stored | $0; 100 GB and 1M requests a month |
| Over the limit | billed | pauses until next month, never billed |
| These headers | yes | not from this repository |

Sources, read 1 January 2027: [new plans](https://aws.amazon.com/amplify/pricing/), and for the Hosting rates
[a third-party summary](https://slashcloudbill.com/blog/aws-amplify-pricing/) only. AWS's own page for those rates was not found, and
whether a new account can still create a Hosting app was not confirmed. The console shows both; check before the first deployment.

## Cost, Amplify Hosting

A visit to the home page that plays no film is about 0.6 MB. Its film adds 1.4 MB (AV1) or 1.5 MB (H.264), the one on the compare page as much again. The programs' downloads stay on GitHub.

| Visits a month | Served, if 1 in 4 plays the film | Cost at $0.15/GB, no free tier |
|---|---|---|
| 1,000 | about 1 GB | about $0.15 |
| 10,000 | about 10 GB | about $1.50 |
| 100,000 (a front page) | about 100 GB | about $15 |

Builds take under a minute: cents a month.

## Budget alarm, before anything else

Billing and Cost Management → Budgets → Create budget → Use a template → **Monthly cost budget**. Amount: $10. Add your e-mail. Create.
An alarm only tells you; it stops nothing. To stop serving: Amplify → the app → App settings → General → Delete app, and point the
domain back at GitHub Pages.

## Console steps

1. Merge the site into `main`.
2. Sign in, pick a region, open [Amplify](https://console.aws.amazon.com/amplify/). Choose the Hosting path: **Create new app** / **Deploy an app** → **GitHub**.
3. Install the Amplify GitHub App for `G26karthik/opr` only.
4. Branch `main`. Amplify finds `amplify.yml`; keep it. Leave the service role empty: a static site needs none.
5. **Save and deploy.** The address is `https://main.<app id>.amplifyapp.com`.
6. **Hosting → Rewrites and redirects**: delete any rule that sends everything to `/index.html`, and add
   `[{"source": "/<*>", "status": "404", "target": "/404.html"}]`.
7. Check: `/`, `/compare/`, `/privacy/`, `/extension/privacy/` (the browser stores link there), an address that does not exist,
   the film on `/` and the one on `/compare/`, and the browser console for Content-Security-Policy errors.

## The address the pages call their own

`site/build.py` takes `SITE_BASE`; without it, it uses the branch's `amplifyapp.com` address. Branches other than `main` and pull
request previews carry `noindex`.

Once Amplify is the main home: **Hosting → Environment variables**, `SITE_BASE` = `https://your.domain/`, redeploy. Publish the fallback
with the same address, so that search engines see one site: `SITE_BASE=https://your.domain/ sh site/publish.sh`.
Until then, leave it unset and do not announce the Amplify address.

## Custom domain

**Hosting → Custom domains → Add domain.** With Route 53 the records are made for you (a hosted zone costs $0.50 a month). With another
DNS provider, keep it there and copy the two records Amplify shows (the certificate check and the CNAME). The certificate is free.
Keep the old GitHub Pages address alive: the extension's store listings and released programs may link to it.

## Pull request previews

**Hosting → Previews** → install the GitHub App → turn on for `main`. Each pull request gets its own address and a comment with it.
The repository is public: this works only while the app has no service role, so give it none. A preview runs the pull request's build
commands, so read a stranger's change to `amplify.yml` or `site/` with that in mind. Close finished pull requests.

## Rollback

The app → branch `main` → the deployment history → an earlier good build → **Redeploy this version**. Or revert the commit on `main`.
If Amplify itself is the problem, move the DNS record back to GitHub Pages.

## What can go wrong in a build

- GitHub does not answer the release query (no token, 60 an hour for each address): the build fails on purpose and the last good
  deployment stays. Redeploy later.
- `python3`, 3.9 or newer, is expected on Amplify's build image; if the first build says otherwise, that is the first thing to fix.
- A release reaches the website only when Amplify builds again: redeploy after publishing one, and refresh `site/release.json`.
