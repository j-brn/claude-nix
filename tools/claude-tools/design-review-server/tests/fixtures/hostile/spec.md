# Hostile mockup

A test task for the design review page. `index.html` tries to leave its frame in every
way the page has to block; `top.svg` carries a script and must never open as a page.
Variant A is the escape list, variant B the SVG. `meta.html` and `link.html` make the same
attempts without a script: a static refresh, and links and a form for a test driver to click.
`forge.html` floods the page with forged area answers and answers a real request with
oversized and ill-typed data; `mimic.html` imitates the page's controls, disables the helper
script, reloads itself and links to a missing page and to `forge.html`.
