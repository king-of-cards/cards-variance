import { useCallback, useEffect, useMemo, useState } from "react";
import type { ChangeEvent } from "react";
import { Link, useNavigate } from "react-router-dom";
import TopBar from "../components/TopBar";
import { apiFetch, clearToken, formatSize, ApiError } from "../api";
import type { CardRow, CardStatus, CatalogStatus, ImageResult, ImportResponse } from "../api";
import "../dashboard.css";
import "../upload.css";
import "../catalogue.css";

// Each request to the backend stays under its 25 MB limit
const BATCH_BYTES = 20 * 1024 * 1024;
const BATCH_FILES = 40;

const TEMPLATE =
  "sku,image_url,name,size,colour,design\n" +
  "KC-1001,https://example.com/cards/KC-1001.jpg,Red floral wedding card,5 x 7 in,Red,Floral\n" +
  "KC-1002,https://example.com/cards/KC-1002.jpg,Gold Ganesha invite,6 x 6 in,Gold,Religious\n";

function downloadTemplate() {
  const blob = new Blob([TEMPLATE], { type: "text/csv" });
  const url = URL.createObjectURL(blob);
  const a = document.createElement("a");
  a.href = url;
  a.download = "card-sku-list-template.csv";
  a.click();
  URL.revokeObjectURL(url);
}

// Splits files into groups that each fit in one upload
function batches(files: File[]): File[][] {
  const out: File[][] = [];
  let current: File[] = [];
  let size = 0;
  for (const f of files) {
    if (current.length > 0 && (size + f.size > BATCH_BYTES || current.length >= BATCH_FILES)) {
      out.push(current);
      current = [];
      size = 0;
    }
    current.push(f);
    size += f.size;
  }
  if (current.length > 0) out.push(current);
  return out;
}

const STATUS_LABEL: Record<CardStatus, string> = {
  ready: "Ready",
  pending: "Processing",
  failed: "Failed",
};

export default function Catalogue() {
  const navigate = useNavigate();
  const [status, setStatus] = useState<CatalogStatus | null>(null);
  const [cards, setCards] = useState<CardRow[]>([]);
  const [error, setError] = useState("");

  // SKU list import
  const [listFile, setListFile] = useState<File | null>(null);
  const [refresh, setRefresh] = useState(false);
  const [importing, setImporting] = useState(false);
  const [importResult, setImportResult] = useState<ImportResponse | null>(null);
  const [importError, setImportError] = useState("");

  // Image upload
  const [imageFiles, setImageFiles] = useState<File[]>([]);
  const [imageProgress, setImageProgress] = useState<{ sent: number; total: number } | null>(null);
  const [imageResults, setImageResults] = useState<ImageResult[]>([]);
  const [imageError, setImageError] = useState("");

  // Table filters
  const [filter, setFilter] = useState("");
  const [statusFilter, setStatusFilter] = useState<"all" | CardStatus>("all");

  // 401 anywhere on this page: back to login
  const handleError = useCallback(
    (err: unknown, setter: (m: string) => void) => {
      if (err instanceof ApiError && err.status === 401) {
        clearToken();
        navigate("/login", { replace: true });
        return;
      }
      setter(err instanceof Error ? err.message : "Something went wrong. Try again.");
    },
    [navigate]
  );

  // Loads the counts and the card table
  const loadAll = useCallback(
    () =>
      Promise.all([apiFetch<CatalogStatus>("/catalog/status"), apiFetch<CardRow[]>("/catalog/cards")])
        .then(([s, c]) => {
          setStatus(s);
          setCards(c);
        })
        .catch((err) => handleError(err, setError)),
    [handleError]
  );

  useEffect(() => {
    loadAll();
  }, [loadAll]);

  // While an import runs, check progress every 2 seconds
  const running = status?.job.running ?? false;
  useEffect(() => {
    if (!running) return;
    const timer = setInterval(async () => {
      try {
        const s = await apiFetch<CatalogStatus>("/catalog/status");
        setStatus(s);
        if (!s.job.running) loadAll(); // finished: refresh the table
      } catch (err) {
        handleError(err, setError);
      }
    }, 2000);
    return () => clearInterval(timer);
  }, [running, loadAll, handleError]);

  async function handleImport() {
    if (!listFile) return;
    setImporting(true);
    setImportError("");
    setImportResult(null);
    const form = new FormData();
    form.append("file", listFile);
    try {
      const result = await apiFetch<ImportResponse>(`/catalog/import${refresh ? "?refresh=true" : ""}`, {
        method: "POST",
        body: form,
      });
      setImportResult(result);
      setListFile(null);
      await loadAll();
    } catch (err) {
      handleError(err, setImportError);
    } finally {
      setImporting(false);
    }
  }

  async function handleImages() {
    if (imageFiles.length === 0) return;
    setImageError("");
    setImageResults([]);
    const groups = batches(imageFiles);
    const all: ImageResult[] = [];
    setImageProgress({ sent: 0, total: imageFiles.length });
    try {
      for (const group of groups) {
        const form = new FormData();
        group.forEach((f) => form.append("files", f));
        const results = await apiFetch<ImageResult[]>("/catalog/images", { method: "POST", body: form });
        all.push(...results);
        setImageResults([...all]);
        setImageProgress((p) => (p ? { ...p, sent: p.sent + group.length } : p));
      }
      setImageFiles([]);
      await loadAll();
    } catch (err) {
      handleError(err, setImageError);
    } finally {
      setImageProgress(null);
    }
  }

  async function handleDelete(sku: string) {
    if (!window.confirm(`Remove ${sku} from the catalogue?`)) return;
    try {
      await apiFetch(`/catalog/cards/${encodeURIComponent(sku)}`, { method: "DELETE" });
      setCards((prev) => prev.filter((c) => c.sku !== sku));
      apiFetch<CatalogStatus>("/catalog/status").then(setStatus).catch(() => {});
    } catch (err) {
      handleError(err, setError);
    }
  }

  const shown = useMemo(() => {
    const text = filter.trim().toLowerCase();
    return cards.filter(
      (c) =>
        (statusFilter === "all" || c.status === statusFilter) &&
        (!text ||
          c.sku.toLowerCase().includes(text) ||
          (c.name ?? "").toLowerCase().includes(text))
    );
  }, [cards, filter, statusFilter]);

  const job = status?.job;
  const percent = job && job.total > 0 ? Math.round((job.done / job.total) * 100) : 0;
  const imageBytes = imageFiles.reduce((sum, f) => sum + f.size, 0);
  const imageFailures = imageResults.filter((r) => !r.ok);

  return (
    <div className="app-page dash-bg">
      <TopBar />
      <main className="dash">
        <header className="cat-header">
          <div>
            <h1>Card catalogue</h1>
            <p>
              The SKUs customers can search. Each card needs a SKU and an image.
              Customers search on the <Link to="/find">Find related cards</Link> page.
            </p>
          </div>
          {status && (
            <dl className="cat-counts">
              <div><dt>Cards</dt><dd>{status.total}</dd></div>
              <div><dt>Ready</dt><dd className="ok">{status.ready}</dd></div>
              <div><dt>Processing</dt><dd>{status.pending}</dd></div>
              <div><dt>Failed</dt><dd className={status.failed ? "bad" : ""}>{status.failed}</dd></div>
            </dl>
          )}
        </header>

        {error && <p className="form-error" role="alert">{error}</p>}

        {job?.running && (
          <section className="panel progress-panel" aria-live="polite">
            <div className="panel-head">
              <h2 className="panel-title">Processing card images</h2>
              <span className="panel-meta">
                {job.done} of {job.total}
                {job.failed > 0 && ` · ${job.failed} failed`}
              </span>
            </div>
            <div className="progress" role="progressbar" aria-valuenow={percent} aria-valuemin={0} aria-valuemax={100}>
              <span style={{ width: `${percent}%` }} />
            </div>
            <p className="panel-note">You can leave this page. Processing carries on in the background.</p>
          </section>
        )}

        <section className="dash-grid cat-grid">
          {/* ---------- SKU list ---------- */}
          <article className="panel">
            <h2 className="panel-title">Upload SKU list</h2>
            <p className="panel-note wide">
              CSV or Excel with columns <code>sku</code> and <code>image_url</code>. Optional:{" "}
              <code>name</code>, <code>size</code>, <code>colour</code>, <code>design</code>. These
              labels make results more exact. Upload the same list again to update it: only changed
              images are downloaded again.
            </p>
            <button type="button" className="link-button" onClick={downloadTemplate}>
              Download template
            </button>

            <label className="file-pick">
              <input
                type="file"
                accept=".csv,.xlsx"
                onChange={(e: ChangeEvent<HTMLInputElement>) => {
                  setListFile(e.target.files?.[0] ?? null);
                  setImportResult(null);
                  setImportError("");
                  e.target.value = "";
                }}
              />
              <span>{listFile ? listFile.name : "Choose CSV or XLSX file"}</span>
            </label>

            <label className="check">
              <input type="checkbox" checked={refresh} onChange={(e) => setRefresh(e.target.checked)} />
              Download every image again, even unchanged ones
            </label>

            {importError && <p className="form-error" role="alert">{importError}</p>}

            <button
              type="button"
              className="primary-button"
              onClick={handleImport}
              disabled={!listFile || importing || running}
            >
              {importing ? "Uploading…" : running ? "Import running…" : "Upload SKU list"}
            </button>

            {importResult && (
              <div className="result-box" role="status">
                <p>{importResult.message}</p>
                <p className="muted">
                  {importResult.rows_read} rows read · {importResult.queued} new or changed images ·{" "}
                  {importResult.unchanged} unchanged
                </p>
                {importResult.problems.length > 0 && (
                  <>
                    <p className="bad">{importResult.problems.length} row(s) skipped:</p>
                    <ul className="problem-list">
                      {importResult.problems.slice(0, 50).map((p) => (
                        <li key={`${p.line}-${p.sku}`}>
                          Row {p.line}
                          {p.sku && ` (${p.sku})`}: {p.reason}
                        </li>
                      ))}
                    </ul>
                  </>
                )}
              </div>
            )}
          </article>

          {/* ---------- Image files ---------- */}
          <article className="panel">
            <h2 className="panel-title">Or upload card images</h2>
            <p className="panel-note wide">
              Name each file after its SKU, like <code>KC-1042.jpg</code>. An image for a SKU that
              already exists replaces the old one and keeps its labels.
            </p>

            <label className="file-pick">
              <input
                type="file"
                multiple
                accept=".jpg,.jpeg,.png,.webp,.gif"
                onChange={(e) => {
                  setImageFiles(Array.from(e.target.files ?? []));
                  setImageResults([]);
                  setImageError("");
                  e.target.value = "";
                }}
              />
              <span>
                {imageFiles.length > 0
                  ? `${imageFiles.length} image${imageFiles.length === 1 ? "" : "s"} (${formatSize(imageBytes)})`
                  : "Choose card images"}
              </span>
            </label>

            {imageError && <p className="form-error" role="alert">{imageError}</p>}

            <button
              type="button"
              className="primary-button"
              onClick={handleImages}
              disabled={imageFiles.length === 0 || imageProgress !== null}
            >
              {imageProgress
                ? `Uploading ${imageProgress.sent} of ${imageProgress.total}…`
                : "Upload images"}
            </button>

            {imageResults.length > 0 && (
              <div className="result-box" role="status">
                <p>
                  {imageResults.length - imageFailures.length} of {imageResults.length} image(s) added.
                </p>
                {imageFailures.length > 0 && (
                  <ul className="problem-list">
                    {imageFailures.map((r) => (
                      <li key={r.file}>{r.file}: {r.error}</li>
                    ))}
                  </ul>
                )}
              </div>
            )}
          </article>
        </section>

        {/* ---------- All cards ---------- */}
        <section className="panel">
          <div className="panel-head">
            <h2 className="panel-title">All cards ({cards.length})</h2>
            <div className="table-tools">
              <input
                type="search"
                placeholder="Search SKU or name"
                aria-label="Search SKU or name"
                value={filter}
                onChange={(e) => setFilter(e.target.value)}
              />
              <select
                aria-label="Show cards"
                value={statusFilter}
                onChange={(e) => setStatusFilter(e.target.value as "all" | CardStatus)}
              >
                <option value="all">All</option>
                <option value="ready">Ready</option>
                <option value="pending">Processing</option>
                <option value="failed">Failed</option>
              </select>
            </div>
          </div>

          {cards.length === 0 ? (
            <div className="empty-tile">
              <p>No cards yet. Upload your SKU list or card images above.</p>
            </div>
          ) : (
            <div className="table-wrap">
              <table className="card-table">
                <thead>
                  <tr>
                    <th scope="col"><span className="visually-hidden">Image</span></th>
                    <th scope="col">SKU</th>
                    <th scope="col">Name</th>
                    <th scope="col">Size</th>
                    <th scope="col">Colour</th>
                    <th scope="col">Design</th>
                    <th scope="col">Status</th>
                    <th scope="col"><span className="visually-hidden">Actions</span></th>
                  </tr>
                </thead>
                <tbody>
                  {shown.map((c) => (
                    <tr key={c.sku}>
                      <td>
                        <img className="thumb" src={c.image_url} alt="" loading="lazy" />
                      </td>
                      <td className="sku-cell">
                        {c.status === "ready" ? (
                          <Link to={`/find?sku=${encodeURIComponent(c.sku)}`}>{c.sku}</Link>
                        ) : (
                          c.sku
                        )}
                      </td>
                      <td>{c.name ?? <span className="muted">—</span>}</td>
                      <td>{c.size_label ?? <span className="muted">—</span>}</td>
                      <td>{c.color_label ?? <span className="muted">—</span>}</td>
                      <td>{c.design_label ?? <span className="muted">—</span>}</td>
                      <td>
                        <span className={`badge badge-${c.status}`}>{STATUS_LABEL[c.status]}</span>
                        {c.error && <span className="row-error">{c.error}</span>}
                      </td>
                      <td>
                        <button type="button" className="remove-button" onClick={() => handleDelete(c.sku)}>
                          Remove
                        </button>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
              {shown.length === 0 && <p className="muted pad">No cards match.</p>}
            </div>
          )}
        </section>
      </main>
    </div>
  );
}
