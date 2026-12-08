# Related cards: setup

## New .env settings (all optional)

    # Address customers' browsers use to reach this backend (links to uploaded card images)
    PUBLIC_URL=http://localhost:8080
    # Websites allowed to call the backend, comma-separated
    ALLOWED_ORIGINS=http://localhost:5173

Frontend: set `VITE_API_URL` in the frontend's `.env` if the backend isn't on http://localhost:8080.

## Adding your cards

On the **Catalogue** page (staff login):

1. **SKU list**: CSV or XLSX. Required columns `sku`, `image_url`. Optional `name`, `size`, `colour`, `design`.
   Images download and process in the background (about 1 to 3 minutes for 700 cards).
   Upload the list again any time: only new or changed image links are downloaded again.
   A file with only `sku` + some label columns updates just those labels.
2. **Or image files** named after their SKU (`KC-1042.jpg`).

Rows that fail (broken link, not an image) show as **Failed** with the reason; fix the link and upload the list again.

## How matching works

No outside API. Each card image gets fingerprints for colour, shape/size, design (lines and pattern,
ignoring colour) and overall look. When your list has `size`, `colour` or `design` labels, these are
mixed into the scores, and same-size labels decide the "Same size" group. Add the `size` column:
a photo alone can't tell a 5x7 from a 10x14 card of the same shape.

## Public routes (customers, no login)

    GET  /related?sku=KC-1042&limit=8
    POST /related/image     (form field "image")
    POST /related/link      {"url": "https://..."}
    GET  /skus?q=KC-10      (suggestions while typing)

Customer photos are not saved. Image links are checked so they can't point at private/internal addresses.
