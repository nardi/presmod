// The navigation bar on a narrow screen opens and closes the module tree. An error page
// has no navigation.
const navigation = document.querySelector('nav.navigation');
if (navigation) {
    const toggle = navigation.querySelector('.nav-toggle');
    toggle.addEventListener('click', () => {
        const isOpen = navigation.classList.toggle('open');
        toggle.setAttribute('aria-expanded', String(isOpen));
    });
}

// The server sends an event when a project file changes, and the page then reloads.
new EventSource('/events').addEventListener('message', () => location.reload());

// The report button opens a dialog that posts to /report and downloads the archive.
const reportButton = document.querySelector('.report-button');
const reportDialog = document.querySelector('report-dialog');
if (reportButton && reportDialog) {
    const form = reportDialog.querySelector('form');
    reportButton.addEventListener('click', () => reportDialog.showModal());
    reportDialog.querySelector('.report-cancel').addEventListener('click', () => reportDialog.close());
    form.addEventListener('submit', async (event) => {
        event.preventDefault();
        const data = new FormData(form);
        data.set('target', location.pathname);
        const response = await fetch('/report', { method: 'POST', body: data });
        if (!response.ok) {
            reportDialog.querySelector('.report-error').textContent = 'The report failed: ' + response.status;
            return;
        }
        const blob = await response.blob();
        const url = URL.createObjectURL(blob);
        const link = document.createElement('a');
        link.href = url;
        link.download = 'presmod-report.zip';
        link.click();
        URL.revokeObjectURL(url);
        reportDialog.close();
    });
}
