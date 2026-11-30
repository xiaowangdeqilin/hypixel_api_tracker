// 材质包查看器：图片/文本点击放大（lightbox）。
// 依赖页面里渲染的 .pv-lightbox 容器与 data-pv-* 属性。纯原生 JS，无外部依赖。
(function () {
  'use strict';
  var box = document.querySelector('[data-pv-lightbox]');
  if (!box) return;
  var body = box.querySelector('[data-pv-body]');
  var caption = box.querySelector('[data-pv-caption]');
  var textsPromise = null;

  function loadTexts() {
    if (textsPromise) return textsPromise;
    textsPromise = fetch('assets/packview/texts.json')
      .then(function (r) { return r.ok ? r.json() : {}; })
      .catch(function () { return {}; });
    return textsPromise;
  }

  function open(html, label) {
    body.innerHTML = html;
    caption.textContent = label || '';
    box.hidden = false;
    document.body.style.overflow = 'hidden';
    var closeBtn = box.querySelector('.pv-lightbox-close');
    if (closeBtn) closeBtn.focus();
  }

  function close() {
    box.hidden = true;
    body.innerHTML = '';
    caption.textContent = '';
    document.body.style.overflow = '';
  }

  document.addEventListener('click', function (e) {
    var t = e.target;
    // 关闭：背景或关闭按钮
    if (t.closest && t.closest('[data-pv-close]')) { close(); return; }
    // 图片
    var img = t.closest && t.closest('.pv-image');
    if (img) {
      var src = img.getAttribute('data-pv-src');
      var name = img.getAttribute('data-pv-name') || '';
      open('<img class="pv-full-image" src="' + src + '" alt="' + name + '">', name);
      // 资源包图标多为 7×7~28×21 的小图，按原始尺寸显示会很小；
      // 这里按整数倍放大到至少 320px（保持比例、像素化），大图则维持自适应上限。
      var full = body.querySelector('.pv-full-image');
      if (full) {
        full.addEventListener('load', function () {
          var nw = full.naturalWidth || 1;
          var nh = full.naturalHeight || 1;
          var scale = Math.max(1, Math.min(16, Math.floor(320 / Math.max(nw, nh))));
          full.style.width = (nw * scale) + 'px';
          full.style.height = (nh * scale) + 'px';
        });
        if (full.complete && full.naturalWidth) full.dispatchEvent(new Event('load'));
      }
      return;
    }
    // 文本
    var txt = t.closest && t.closest('.pv-text');
    if (txt) {
      var path = txt.getAttribute('data-pv-text') || '';
      open('<div class="pv-loading">…</div>', path);
      loadTexts().then(function (all) {
        var content = Object.prototype.hasOwnProperty.call(all, path) ? all[path] : '(无文本内容)';
        var pre = document.createElement('pre');
        pre.className = 'pv-full-text';
        pre.textContent = content;
        body.innerHTML = '';
        body.appendChild(pre);
      });
    }
  });

  document.addEventListener('keydown', function (e) {
    if (e.key === 'Escape' && !box.hidden) close();
  });
})();
