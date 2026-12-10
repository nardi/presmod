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
