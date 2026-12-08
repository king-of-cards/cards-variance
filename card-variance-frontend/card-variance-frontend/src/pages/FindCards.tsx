import { useEffect, useMemo, useRef, useState } from "react";
import type { DragEvent, FormEvent } from "react";
import { Link, useSearchParams } from "react-router-dom";
import {
  apiFetch,
  formatGsm,
  getToken,
  postJson,
  thumb,
  ApiError,
} from "../api";
import type { CardHit, RelatedGroup, RelatedResponse } from "../api";
import "../find.css";

// Public page: customers find related cards by SKU, photo or image link.
// The SKU is kept in the address (/find?sku=KC-1042), so results can be shared.

type Mode = "sku" | "photo" | "link";

const MAX_PHOTO_MB = 10;

export default function FindCards() {
  const [params, setParams] = useSearchParams();
  const urlSku = params.get("sku") ?? "";

  const [mode, setMode] = useState<Mode>("sku");
  const [sku, setSku] = useState(urlSku);
  const [suggestions, setSuggestions] = useState<string[]>([]);
  const [photo, setPhoto] = useState<File | null>(null);
  const [link, setLink] = useState("");
  const [dragging, setDragging] = useState(false);

  const [result, setResult] = useState<RelatedResponse | null>(null);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState("");
  const resultsRef = useRef<HTMLDivElement>(null);
  const latestRequest = useRef(0); // ignore answers to searches that were replaced

  // When the SKU in the address changes (typed, shared link, or a result card
  // was clicked), switch to the SKU tab and start loading
  const [shownSku, setShownSku] = useState("");
  if (urlSku !== shownSku) {
    setShownSku(urlSku);
    if (urlSku) {
      setMode("sku");
      setSku(urlSku);
      setLoading(true);
      setError("");
    }
  }
  useEffect(() => {
    if (urlSku)
      finish(
        apiFetch<RelatedResponse>(`/related?sku=${encodeURIComponent(urlSku)}`),
      );
  }, [urlSku]);

  // SKU suggestions while typing
  const suggestFor = mode === "sku" ? sku.trim() : "";
  useEffect(() => {
    if (suggestFor.length < 2) return;
    const timer = setTimeout(() => {
      apiFetch<string[]>(`/skus?q=${encodeURIComponent(suggestFor)}`)
        .then(setSuggestions)
        .catch(() => setSuggestions([]));
    }, 200);
    return () => clearTimeout(timer);
  }, [suggestFor]);
  const shownSuggestions = suggestFor.length >= 2 ? suggestions : [];

  // A preview of the chosen photo; its memory is freed when it changes
  const photoPreview = useMemo(
    () => (photo ? URL.createObjectURL(photo) : null),
    [photo],
  );
  useEffect(() => {
    return () => {
      if (photoPreview) URL.revokeObjectURL(photoPreview);
    };
  }, [photoPreview]);

  // Shows the answer to a search (only the newest one, if several overlap)
  function finish(request: Promise<RelatedResponse>) {
    const id = ++latestRequest.current;
    request
      .then((data) => {
        if (id !== latestRequest.current) return;
        setResult(data);
        requestAnimationFrame(() =>
          resultsRef.current?.scrollIntoView({
            behavior: "smooth",
            block: "start",
          }),
        );
      })
      .catch((err) => {
        if (id !== latestRequest.current) return;
        setResult(null);
        setError(
          err instanceof ApiError
            ? err.message
            : "Something went wrong. Try again.",
        );
      })
      .finally(() => {
        if (id === latestRequest.current) setLoading(false);
      });
  }

  function run(request: () => Promise<RelatedResponse>) {
    setLoading(true);
    setError("");
    finish(request());
  }

  function choosePhoto(file: File | undefined) {
    setError("");
    if (!file) return;
    if (!file.type.startsWith("image/")) {
      setError("Choose an image file (JPG, PNG or WEBP).");
      return;
    }
    if (file.size > MAX_PHOTO_MB * 1024 * 1024) {
      setError(
        `The photo is larger than ${MAX_PHOTO_MB} MB. Use a smaller one.`,
      );
      return;
    }
    setPhoto(file);
  }

  function handleSubmit(e: FormEvent<HTMLFormElement>) {
    e.preventDefault();
    if (mode === "sku") {
      const text = sku.trim();
      if (!text) return setError("Enter a SKU.");
      if (text === urlSku) {
        run(() =>
          apiFetch<RelatedResponse>(`/related?sku=${encodeURIComponent(text)}`),
        );
      } else {
        setParams({ sku: text }); // the effect above runs the search
      }
    } else if (mode === "photo") {
      if (!photo) return setError("Choose a photo of a card.");
      const form = new FormData();
      form.append("image", photo);
      run(() =>
        apiFetch<RelatedResponse>("/related/image", {
          method: "POST",
          body: form,
        }),
      );
    } else {
      if (!link.trim()) return setError("Paste a link to a card image.");
      run(() =>
        postJson<RelatedResponse>("/related/link", { url: link.trim() }),
      );
    }
  }

  function switchMode(next: Mode) {
    setMode(next);
    setError("");
  }

  return (
    <div className="find-page">
      <header className="find-top">
        <Link to="/find" className="find-brand" onClick={() => setResult(null)}>
          King of Cards
        </Link>
        <Link to={getToken() ? "/catalogue" : "/login"} className="staff-link">
          {getToken() ? "Catalogue" : "Staff login"}
        </Link>
      </header>

      <main className="find-main">
        <section className="find-hero">
          <h1>Find related cards</h1>
          <p>
            Enter a card's SKU, or show us a card. We'll find cards in the same
            colours, the same size, a similar design, and ones that look alike.
          </p>

          <div className="mode-tabs" role="tablist" aria-label="Search by">
            {(
              [
                ["sku", "SKU"],
                ["photo", "Photo"],
                ["link", "Image link"],
              ] as const
            ).map(([key, label]) => (
              <button
                key={key}
                type="button"
                role="tab"
                aria-selected={mode === key}
                className={mode === key ? "active" : ""}
                onClick={() => switchMode(key)}
              >
                {label}
              </button>
            ))}
          </div>

          <form className="find-form" onSubmit={handleSubmit} noValidate>
            {mode === "sku" && (
              <div className="field-row">
                <label htmlFor="sku" className="visually-hidden">
                  SKU
                </label>
                <input
                  id="sku"
                  list="sku-suggestions"
                  placeholder="SKU, e.g. KC-1042"
                  autoComplete="off"
                  value={sku}
                  onChange={(e) => setSku(e.target.value)}
                />
                <datalist id="sku-suggestions">
                  {shownSuggestions.map((s) => (
                    <option key={s} value={s} />
                  ))}
                </datalist>
                <button type="submit" disabled={loading}>
                  {loading ? "Searching…" : "Find cards"}
                </button>
              </div>
            )}

            {mode === "photo" && (
              <>
                <label
                  className={`photo-drop${dragging ? " is-dragging" : ""}${photoPreview ? " has-photo" : ""}`}
                  onDragOver={(e) => {
                    e.preventDefault();
                    setDragging(true);
                  }}
                  onDragLeave={() => setDragging(false)}
                  onDrop={(e: DragEvent<HTMLLabelElement>) => {
                    e.preventDefault();
                    setDragging(false);
                    choosePhoto(e.dataTransfer.files[0]);
                  }}
                >
                  <input
                    className="visually-hidden"
                    type="file"
                    accept="image/*"
                    onChange={(e) => {
                      choosePhoto(e.target.files?.[0]);
                      e.target.value = "";
                    }}
                  />
                  {photoPreview ? (
                    <>
                      <img src={photoPreview} alt="Your card" />
                      <span className="drop-hint">
                        Click to choose a different photo
                      </span>
                    </>
                  ) : (
                    <>
                      <span className="drop-title">
                        Drop a photo of a card here
                      </span>
                      <span className="drop-hint">
                        or click to choose one. On a phone you can take a photo.
                      </span>
                    </>
                  )}
                </label>
                <button
                  type="submit"
                  className="wide-submit"
                  disabled={loading || !photo}
                >
                  {loading ? "Searching…" : "Find cards"}
                </button>
              </>
            )}

            {mode === "link" && (
              <div className="field-row">
                <label htmlFor="link" className="visually-hidden">
                  Image link
                </label>
                <input
                  id="link"
                  type="url"
                  placeholder="https://…/card.jpg"
                  value={link}
                  onChange={(e) => setLink(e.target.value)}
                />
                <button type="submit" disabled={loading}>
                  {loading ? "Searching…" : "Find cards"}
                </button>
              </div>
            )}
            {mode === "link" && (
              <p className="field-hint">
                Right-click a card picture on any website, choose "Copy image
                address", and paste it here.
              </p>
            )}

            {error && (
              <p className="form-error" role="alert">
                {error}
              </p>
            )}
          </form>
        </section>

        <div ref={resultsRef}>
          {result && (
            <Results
              data={result}
              photoUrl={result.query.kind === "image" ? photoPreview : null}
            />
          )}
        </div>
      </main>
    </div>
  );
}

// ---------- Results ----------

function Results({
  data,
  photoUrl,
}: {
  data: RelatedResponse;
  photoUrl: string | null;
}) {
  const { query, matched } = data;
  // The customer's own photo or link if there is one, otherwise the catalogue picture
  const showImage = photoUrl ?? query.image_url ?? matched?.image_url;

  return (
    <section className="results" aria-label="Related cards">
      <div className="query-card">
        {showImage && (
          <img src={photoUrl ? showImage : thumb(showImage, 400)} alt="" />
        )}
        <div>
          {matched ? (
            <p className="match-note">
              This looks like <strong>{matched.sku}</strong> from our catalogue
              ({matched.score}% match).
            </p>
          ) : query.kind !== "sku" ? (
            <p className="match-note">
              We couldn't match this to one exact card, so here are the closest
              ones we have.
            </p>
          ) : null}
          <h2>
            {query.sku ? (
              <>
                Cards related to <span className="mono">{query.sku}</span>
              </>
            ) : (
              "Cards related to your card"
            )}
          </h2>
          {query.name && <p className="query-name">{query.name}</p>}
          <div className="query-facts">
            <span>{query.dimensions ?? query.size_label ?? query.shape}</span>
            {query.gsm && <span>{formatGsm(query.gsm)}</span>}
            {query.weight_g != null && <span>{query.weight_g} g</span>}
            <Palette colours={query.palette} />
          </div>
        </div>
      </div>

      {data.groups.map((g) => (
        <GroupSection key={g.key} group={g} />
      ))}
    </section>
  );
}

function GroupSection({ group }: { group: RelatedGroup }) {
  return (
    <section
      className={`group group-${group.key}`}
      aria-labelledby={`group-${group.key}`}
    >
      <div className="group-head">
        <h3 id={`group-${group.key}`}>{group.title}</h3>
        <p>{group.description}</p>
      </div>
      {group.items.length === 0 ? (
        <p className="muted">No other cards yet.</p>
      ) : (
        <ul className="hit-grid">
          {group.items.map((item) => (
            <li key={item.sku}>
              <HitCard item={item} groupKey={group.key} />
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}

function HitCard({
  item,
  groupKey,
}: {
  item: CardHit;
  groupKey: RelatedGroup["key"];
}) {
  // The one label that matters for this group, if the card has it
  const sizeText = [item.dimensions ?? item.size_label, formatGsm(item.gsm)]
    .filter(Boolean)
    .join(" · ");
  const label =
    groupKey === "size"
      ? sizeText || null
      : groupKey === "color"
        ? item.color_label
        : groupKey === "design"
          ? item.design_label
          : null;

  return (
    <Link
      to={`/find?sku=${encodeURIComponent(item.sku)}`}
      className="hit"
      title={`Find cards related to ${item.sku}`}
    >
      <span className="hit-img">
        <img
          src={thumb(item.image_url, 400)}
          alt={item.name ?? `Card ${item.sku}`}
          loading="lazy"
        />
      </span>
      <span className="hit-body">
        <span className="hit-sku mono">{item.sku}</span>
        {item.name && <span className="hit-name">{item.name}</span>}
        <span className="hit-meta">
          {groupKey === "color" ? (
            <Palette colours={item.palette} />
          ) : (
            label && <span>{label}</span>
          )}
          <span className="score" aria-label={`${item.score}% match`}>
            <span className="score-bar">
              <span style={{ width: `${item.score}%` }} />
            </span>
            {item.score}%
          </span>
        </span>
      </span>
    </Link>
  );
}

function Palette({ colours }: { colours: string[] }) {
  if (colours.length === 0) return null;
  return (
    <span
      className="palette"
      aria-label={`Main colours: ${colours.join(", ")}`}
    >
      {colours.map((c) => (
        <span key={c} className="swatch" style={{ background: c }} title={c} />
      ))}
    </span>
  );
}
