import { useState } from "react";
import type { ChangeEvent, DragEvent } from "react";
import { useNavigate } from "react-router-dom";
import TopBar from "../components/TopBar";
import { apiFetch, clearToken, formatSize, ApiError } from "../api";
import "../upload.css";
import "../dashboard.css";

// Same file types and size limit as the backend
const ACCEPTED_TYPES = ".jpg,.jpeg,.png,.webp,.csv,.xlsx";
const MAX_SIZE_MB = 25;

// The JSON the backend sends back (matches the Rust structs)
type UploadedFile = {
  original_name: string;
  saved_as: string;
  size_bytes: number;
};

type UploadResponse = {
  message: string;
  files: UploadedFile[];
};

// The page can be in one of these states
type Status = "idle" | "uploading" | "done" | "error";

export default function Upload() {
  const navigate = useNavigate();
  const [files, setFiles] = useState<File[]>([]);          // chosen, not yet uploaded
  const [uploaded, setUploaded] = useState<UploadedFile[]>([]); // saved by the backend
  const [dragging, setDragging] = useState<boolean>(false);
  const [status, setStatus] = useState<Status>("idle");
  const [message, setMessage] = useState<string>("");

  const totalSize = files.reduce((sum, file) => sum + file.size, 0);

  // Adds newly chosen files to the list
  function addFiles(list: FileList | null) {
    if (!list || list.length === 0) return;
    setFiles((prev) => [...prev, ...Array.from(list)]);
    setStatus("idle");
    setMessage("");
  }

  // When files are picked with the file browser
  function handleSelect(e: ChangeEvent<HTMLInputElement>) {
    addFiles(e.target.files);
    e.target.value = ""; // lets you pick the same file again later
  }

  // When files are dropped onto the drop area
  function handleDrop(e: DragEvent<HTMLLabelElement>) {
    e.preventDefault(); // stop the browser from opening the file
    setDragging(false);
    addFiles(e.dataTransfer.files);
  }

  function removeFile(index: number) {
    setFiles((prev) => prev.filter((_, i) => i !== index));
  }

  // Sends the files to the Rust backend
  async function handleUpload() {
    if (files.length === 0) return;

    if (totalSize > MAX_SIZE_MB * 1024 * 1024) {
      setStatus("error");
      setMessage(
        `These files add up to ${formatSize(totalSize)}. Upload ${MAX_SIZE_MB} MB or less at a time.`
      );
      return;
    }

    // FormData packs files the way the backend's Multipart expects
    const formData = new FormData();
    files.forEach((file) => formData.append("files", file));

    setStatus("uploading");
    setMessage("");

    try {
      // apiFetch adds the login token for us
      const data = await apiFetch<UploadResponse>("/upload", {
        method: "POST",
        body: formData,
      });
      setUploaded((prev) => [...data.files, ...prev]);
      setFiles([]);
      setStatus("done");
      setMessage(data.message);
    } catch (err) {
      // 401 = not logged in or session expired: go back to login
      if (err instanceof ApiError && err.status === 401) {
        clearToken();
        navigate("/login", { replace: true });
        return;
      }
      setStatus("error");
      setMessage(err instanceof Error ? err.message : "Upload failed. Try again.");
    }
  }

  return (
    <div className="app-page">
    <TopBar />
    <main className="upload-page">
      <header className="upload-header">
        <h1>Upload cards</h1>
        <p>Add card images or a card data file. JPG, PNG, WEBP, CSV or XLSX, up to {MAX_SIZE_MB} MB at a time.</p>
      </header>

      {/* The label makes the whole area clickable and keyboard-focusable via the input inside */}
      <label
        className={`drop-zone${dragging ? " is-dragging" : ""}`}
        onDragOver={(e) => { e.preventDefault(); setDragging(true); }}
        onDragLeave={() => setDragging(false)}
        onDrop={handleDrop}
      >
        <span className="crop tl" aria-hidden="true" />
        <span className="crop tr" aria-hidden="true" />
        <span className="crop bl" aria-hidden="true" />
        <span className="crop br" aria-hidden="true" />

        <input
          className="visually-hidden"
          type="file"
          multiple
          accept={ACCEPTED_TYPES}
          onChange={handleSelect}
        />
        <span className="drop-title">Drop files here</span>
        <span className="drop-hint">or click to choose from your computer</span>
      </label>

      {files.length > 0 && (
        <section className="file-section" aria-label="Files ready to upload">
          <h2>Ready to upload ({files.length})</h2>
          <ul className="file-list">
            {files.map((file, index) => (
              <li key={`${file.name}-${index}`}>
                <span className="file-name">{file.name}</span>
                <span className="file-size">{formatSize(file.size)}</span>
                <button
                  type="button"
                  className="remove-button"
                  onClick={() => removeFile(index)}
                  disabled={status === "uploading"}
                >
                  Remove
                </button>
              </li>
            ))}
          </ul>

          <button
            type="button"
            className="upload-button"
            onClick={handleUpload}
            disabled={status === "uploading"}
          >
            {status === "uploading"
              ? "Uploading…"
              : `Upload ${files.length} file${files.length === 1 ? "" : "s"} (${formatSize(totalSize)})`}
          </button>
        </section>
      )}

      {status === "error" && <p className="form-error" role="alert">{message}</p>}
      {status === "done" && <p className="form-success" role="status">{message}</p>}

      {uploaded.length > 0 && (
        <section className="file-section" aria-label="Uploaded files">
          <h2>Uploaded</h2>
          <ul className="file-list">
            {uploaded.map((file) => (
              <li key={file.saved_as}>
                <span className="file-name">{file.original_name}</span>
                <span className="file-size">{formatSize(file.size_bytes)}</span>
                <span className="file-saved">Saved</span>
              </li>
            ))}
          </ul>
        </section>
      )}
    </main>
    </div>
  );
}