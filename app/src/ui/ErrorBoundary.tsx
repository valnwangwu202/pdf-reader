import { Component, type ReactNode } from "react";

/** Shows a plain message instead of a blank window if part of the interface breaks. */
export class ErrorBoundary extends Component<{ children: ReactNode }, { error: Error | null }> {
  state: { error: Error | null } = { error: null };

  static getDerivedStateFromError(error: Error) {
    return { error };
  }

  render() {
    if (!this.state.error) return this.props.children;
    return (
      <div className="crash">
        <h2>Something went wrong in this document's view</h2>
        <p>Your file on disk has not been touched. You can close this tab and open the file again.</p>
        <pre>{this.state.error.message}</pre>
      </div>
    );
  }
}
