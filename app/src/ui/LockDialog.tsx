import { useState } from "react";
import type { Security } from "../backend";

interface Props {
  /** True when the file already has a password or other protection. */
  locked: boolean;
  /** True while the file is being saved. */
  busy: boolean;
  onApply(security: Security): void;
  onClose(): void;
}

/** Longest password the PDF format takes, counted the way it is stored. */
const LONGEST = 127;

/** Puts a password on the document, changes it, or takes it off. Each of these saves the file. */
export function LockDialog({ locked, busy, onApply, onClose }: Props) {
  const [first, setFirst] = useState("");
  const [second, setSecond] = useState("");
  const tooLong = new TextEncoder().encode(first).length > LONGEST;
  const differ = second.length > 0 && first !== second;
  const ready = first.length > 0 && first === second && !tooLong && !busy;
  return (
    <div className="modal-backdrop">
      <form
        className="modal lock-dialog"
        onSubmit={(e) => {
          e.preventDefault();
          if (ready) onApply({ kind: "set", password: first });
        }}
        onKeyDown={(e) => e.key === "Escape" && !busy && onClose()}
      >
        <h2>{locked ? "Change or remove the password" : "Protect with a password"}</h2>
        <p>
          {locked
            ? "This file is protected. You can give it a new password, or take the protection off."
            : "The file will ask for this password every time it is opened, in this app and in any other."}
        </p>
        <input type="password" autoFocus value={first} aria-label="New password" placeholder="New password" onChange={(e) => setFirst(e.target.value)} />
        <input type="password" value={second} aria-label="New password again" placeholder="The same password again" onChange={(e) => setSecond(e.target.value)} />
        {differ && <p className="modal-error">The two do not match yet.</p>}
        {tooLong && <p className="modal-error">That is too long. Use a shorter password.</p>}
        <p className="lock-warning">Keep the password somewhere safe. If it is lost, nobody can open the file again, not even this app.</p>
        <div className="modal-actions">
          {locked && (
            <button type="button" className="lock-remove" disabled={busy} onClick={() => onApply({ kind: "remove" })}>
              Remove password
            </button>
          )}
          <button type="button" className="lock-cancel" disabled={busy} onClick={onClose}>
            Cancel
          </button>
          <button type="submit" className="primary lock-apply" disabled={!ready}>
            {busy ? "Saving…" : locked ? "Change and save" : "Protect and save"}
          </button>
        </div>
      </form>
    </div>
  );
}
