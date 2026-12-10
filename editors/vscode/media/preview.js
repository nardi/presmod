// Contains the script for the poster webview. It replaces the poster when the extension
// sends a new version, scrolls to the heading for a source line and sends link clicks
// and double-clicks on headings to the extension.
(function () {
    const vscode = acquireVsCodeApi();
    const container = document.getElementById("poster");

    // Returns the last heading for `file` whose line is at most `line`.
    function findHeading(file, line) {
        let found = null;
        for (const element of container.querySelectorAll("[data-file][data-line]")) {
            if (element.dataset.file === file && Number(element.dataset.line) <= line) {
                if (found === null || Number(element.dataset.line) >= Number(found.dataset.line)) {
                    found = element;
                }
            }
        }
        return found;
    }

    window.addEventListener("message", (event) => {
        const message = event.data;
        if (message.type === "update") {
            // The scroll position stays the same, so that an update while the user types
            // does not move the poster.
            const position = window.scrollY;
            container.innerHTML = message.html;
            window.scrollTo(0, position);
        } else if (message.type === "scrollToLine") {
            const heading = findHeading(message.file, message.line);
            if (heading !== null) {
                heading.scrollIntoView({ block: "start" });
            }
        } else if (message.type === "scrollToId") {
            const element = message.id === "" ? null : document.getElementById(message.id);
            if (element !== null) {
                element.scrollIntoView({ block: "start" });
            } else {
                window.scrollTo(0, 0);
            }
        }
    });

    document.addEventListener("click", (event) => {
        const link = event.target.closest("a[data-poster]");
        if (link === null) {
            return;
        }
        event.preventDefault();
        const href = link.getAttribute("href");
        const hashIndex = href.indexOf("#");
        vscode.postMessage({
            type: "openPoster",
            module: link.dataset.poster,
            id: hashIndex < 0 ? "" : href.slice(hashIndex + 1),
        });
    });

    document.addEventListener("dblclick", (event) => {
        const heading = event.target.closest("[data-file][data-line]");
        if (heading !== null) {
            vscode.postMessage({
                type: "openFile",
                file: heading.dataset.file,
                line: Number(heading.dataset.line),
            });
        }
    });

    vscode.postMessage({ type: "ready" });
})();
