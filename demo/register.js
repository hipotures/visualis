const message = document.getElementById('message');
const badge = document.createElement('span');
badge.className = 'tm-badge';
badge.textContent = 'Demo';
badge.title = 'Public replay · source changes are temporary';
// These trials run for seconds or minutes. Show their full time span on first visit.
document.getElementById('range').value = '0';
document.querySelector('.tm-brand').after(badge);
// The live form builds a FormData object before serializing its request.
// Replace any entered value locally. The simulator needs only its presence.
const form = document.getElementById('source-form');
const token = form.elements.token;
token.nextElementSibling.textContent = 'Demo only. Use 32–256 dummy characters. Never enter a real token.';
form.addEventListener('formdata', ({formData}) => {
  if (formData.get('token')) formData.set('token', 'x'.repeat(32));
});
document.getElementById('catalog-refresh').textContent = 'Load saved catalog';
document.getElementById('catalog-state').textContent = 'Public SW4 snapshot available';
try {
  if (!('serviceWorker' in navigator)) throw Error('Enable service workers and use HTTPS or localhost.');
  message.textContent = 'Loading public experiments…';
  const registration = await navigator.serviceWorker.register('./service-worker.js');
  const controlled = () => navigator.serviceWorker.controller?.scriptURL === new URL('service-worker.js',registration.scope).href;
  if (!controlled()) {
    await new Promise((resolve,reject) => {
      const timeout = setTimeout(() => reject(Error('Service worker did not start. Reload the page.')),15000);
      navigator.serviceWorker.addEventListener('controllerchange', () => {
        if (controlled()) { clearTimeout(timeout); resolve(); }
      });
    });
  }
  await import('./live/app.js');
} catch (error) {
  message.textContent = 'Cannot open demo. '+error.message;
  message.dataset.error = '';
}
