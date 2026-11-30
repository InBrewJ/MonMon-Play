(function () {
  'use strict';

  var DISMISSED_PAYDAY_KEY = 'monmon-disco-dismissed-payday';
  var DISMISSED_SNACKBARS_KEY = 'monmon-dismissed-snackbars';

  var canvas, ctx;
  var sparkles = [];
  var animFrameId = null;
  var isRunning = false;
  var maxSparkles = 50;
  var currentPaydayState = {
    isPayday: false,
    paydayDate: '',
    dangerDay: '25th'
  };

  var DISCO_COLORS = [
    '#ffffff', // Diamond white
    '#fde047', // Champagne gold
    '#67e8f9', // Electric cyan
    '#f472b6', // Hot pink
    '#c084fc', // Neon purple
    '#34d399', // Mint emerald
    '#fed7aa'  // Warm peach
  ];

  function getDismissedPayday(storage) {
    var store = storage || (typeof localStorage !== 'undefined' ? localStorage : null);
    if (!store) return null;
    try {
      return store.getItem(DISMISSED_PAYDAY_KEY);
    } catch (e) {
      return null;
    }
  }

  function saveDismissedPayday(paydayDate, storage) {
    var store = storage || (typeof localStorage !== 'undefined' ? localStorage : null);
    if (!store || !paydayDate) return;
    try {
      store.setItem(DISMISSED_PAYDAY_KEY, paydayDate);
    } catch (e) {}
  }

  /**
   * Pure decision function for whether Payday Disco Mode should activate.
   * Dismissal is keyed by `state.paydayDate` (YYYY-MM-DD) in localStorage so
   * tapping the disco ball keeps it dismissed across reloads/sessions until
   * the next payday arrives.
   */
  function shouldActivateDiscoState(state, searchString, dismissedPayday) {
    var params = new URLSearchParams(searchString || '');
    if (params.get('disco') === 'true') {
      return true;
    }
    if (params.get('disco') === 'false') {
      return false;
    }
    if (!state || !state.isPayday) {
      return false;
    }
    if (state.paydayDate && dismissedPayday === state.paydayDate) {
      return false;
    }
    return true;
  }

  function Sparkle(w, h, originX, originY) {
    this.reset(w, h, originX, originY, true);
  }

  Sparkle.prototype.reset = function (w, h, originX, originY, randomStart) {
    this.x = randomStart ? Math.random() * w : (originX + (Math.random() - 0.5) * 80);
    this.y = randomStart ? Math.random() * h : (originY + Math.random() * 20);
    this.size = 2 + Math.random() * 3.5;
    this.color = DISCO_COLORS[Math.floor(Math.random() * DISCO_COLORS.length)];
    this.alpha = randomStart ? Math.random() * 0.9 : 0.05;
    this.phase = Math.random() * Math.PI * 2;
    this.twinkleSpeed = 0.03 + Math.random() * 0.04;
    this.rotation = Math.random() * Math.PI;
    this.rotSpeed = (Math.random() - 0.5) * 0.03;

    // Gentle outward radiating drifting velocity
    var angle = Math.random() * Math.PI * 2;
    var speed = 0.2 + Math.random() * 0.6;
    this.vx = Math.cos(angle) * speed;
    this.vy = Math.sin(angle) * speed * 0.7 + 0.15; // slightly downward drift
  };

  Sparkle.prototype.update = function (w, h, originX, originY) {
    this.phase += this.twinkleSpeed;
    this.alpha = 0.15 + (Math.sin(this.phase) * 0.5 + 0.5) * 0.8;
    this.x += this.vx;
    this.y += this.vy;
    this.rotation += this.rotSpeed;

    if (this.x < -20 || this.x > w + 20 || this.y < -20 || this.y > h + 20 || this.phase > Math.PI * 8) {
      this.reset(w, h, originX, originY, false);
    }
  };

  Sparkle.prototype.draw = function (ctx) {
    ctx.save();
    ctx.translate(this.x, this.y);
    ctx.rotate(this.rotation);
    ctx.globalAlpha = Math.max(0, Math.min(1, this.alpha));

    // Soft radiant glow halo
    var grad = ctx.createRadialGradient(0, 0, 0, 0, 0, this.size * 2.2);
    grad.addColorStop(0, this.color);
    grad.addColorStop(1, 'rgba(255, 255, 255, 0)');
    ctx.fillStyle = grad;
    ctx.beginPath();
    ctx.arc(0, 0, this.size * 2.2, 0, Math.PI * 2);
    ctx.fill();

    // 4-pointed diamond star sparkle
    ctx.beginPath();
    var s = this.size * 1.5;
    ctx.moveTo(-s, 0);
    ctx.quadraticCurveTo(0, 0, 0, -s);
    ctx.quadraticCurveTo(0, 0, s, 0);
    ctx.quadraticCurveTo(0, 0, 0, s);
    ctx.quadraticCurveTo(0, 0, -s, 0);
    ctx.fillStyle = '#ffffff';
    ctx.fill();

    ctx.restore();
  };

  function getDiscoBallOrigin() {
    var slot = document.getElementById('disco-header-slot');
    if (slot) {
      var rect = slot.getBoundingClientRect();
      return { x: rect.left + rect.width / 2, y: rect.top + rect.height / 2 };
    }
    return { x: window.innerWidth / 2, y: 30 };
  }

  function resizeCanvas() {
    if (!canvas) return;
    canvas.width = window.innerWidth;
    canvas.height = window.innerHeight;
  }

  function loop() {
    if (!isRunning) return;
    var w = canvas.width;
    var h = canvas.height;
    ctx.clearRect(0, 0, w, h);

    var origin = getDiscoBallOrigin();
    for (var i = 0; i < sparkles.length; i++) {
      sparkles[i].update(w, h, origin.x, origin.y);
      sparkles[i].draw(ctx);
    }
    animFrameId = requestAnimationFrame(loop);
  }

  function startSparkles() {
    if (isRunning) return;
    if (!canvas) {
      canvas = document.createElement('canvas');
      canvas.id = 'disco-sparkles-canvas';
      document.body.appendChild(canvas);
      ctx = canvas.getContext('2d');
      window.addEventListener('resize', resizeCanvas);
    }
    resizeCanvas();
    sparkles = [];
    var origin = getDiscoBallOrigin();
    for (var i = 0; i < maxSparkles; i++) {
      sparkles.push(new Sparkle(canvas.width, canvas.height, origin.x, origin.y));
    }
    canvas.style.display = 'block';
    isRunning = true;
    animFrameId = requestAnimationFrame(loop);
  }

  function stopSparkles() {
    isRunning = false;
    if (animFrameId) {
      cancelAnimationFrame(animFrameId);
      animFrameId = null;
    }
    if (canvas) {
      canvas.style.display = 'none';
      ctx.clearRect(0, 0, canvas.width, canvas.height);
    }
  }

  function loadDismissedSnackbars(paydayDate) {
    try {
      var raw = localStorage.getItem(DISMISSED_SNACKBARS_KEY);
      if (!raw) return {};
      var parsed = JSON.parse(raw);
      if (parsed && parsed.paydayDate === paydayDate && parsed.dismissed) {
        return parsed.dismissed;
      }
    } catch (e) {}
    return {};
  }

  function saveDismissedSnackbars(paydayDate, dismissed) {
    try {
      localStorage.setItem(
        DISMISSED_SNACKBARS_KEY,
        JSON.stringify({ paydayDate: paydayDate || '', dismissed: dismissed })
      );
    } catch (e) {}
  }

  function initSnackbars(dangerDay, paydayDate) {
    if (document.getElementById('payday-snackbar-container')) return;

    var container = document.createElement('div');
    container.id = 'payday-snackbar-container';
    document.body.appendChild(container);

    var resolvedDay = dangerDay && dangerDay.trim() !== '' ? dangerDay.trim() : '25th';

    var messages = [
      { id: 'shop', icon: '🛒', text: "don't shop when you have loads of cash" },
      { id: 'danger', icon: '⏳', text: "loads of money now isn't loads of money on the " + resolvedDay },
      { id: 'calm', icon: '🌱', text: "be calm, think of the future" }
    ];

    var dismissed = loadDismissedSnackbars(paydayDate);

    messages.forEach(function (msg, idx) {
      if (dismissed[msg.id]) return;

      setTimeout(function () {
        if (!container.parentElement || !isRunning) return;

        var bar = document.createElement('div');
        bar.className = 'payday-snackbar';
        bar.setAttribute('data-msg-id', msg.id);

        var icon = document.createElement('div');
        icon.className = 'payday-snackbar-icon';
        icon.textContent = msg.icon;

        var text = document.createElement('div');
        text.className = 'payday-snackbar-text';
        text.textContent = msg.text;

        var closeBtn = document.createElement('button');
        closeBtn.className = 'payday-snackbar-close';
        closeBtn.type = 'button';
        closeBtn.innerHTML = '&times;';
        closeBtn.setAttribute('aria-label', 'Dismiss notification');

        closeBtn.addEventListener('click', function () {
          bar.style.animation = 'snackbarSlideOut 0.25s forwards';
          dismissed[msg.id] = true;
          saveDismissedSnackbars(paydayDate, dismissed);
          setTimeout(function () {
            if (bar.parentElement) {
              bar.parentElement.removeChild(bar);
            }
          }, 250);
        });

        bar.appendChild(icon);
        bar.appendChild(text);
        bar.appendChild(closeBtn);
        container.appendChild(bar);
      }, idx * 400 + 300);
    });
  }

  function removeSnackbars() {
    var container = document.getElementById('payday-snackbar-container');
    if (container && container.parentElement) {
      container.parentElement.removeChild(container);
    }
  }

  function setDiscoMode(active) {
    var slot = document.getElementById('disco-header-slot');
    if (slot) {
      slot.style.display = active ? 'flex' : 'none';
    }
    if (active) {
      startSparkles();
      initSnackbars(currentPaydayState.dangerDay, currentPaydayState.paydayDate);
    } else {
      stopSparkles();
      removeSnackbars();
    }
  }

  function dismissDiscoUntilNextPayday() {
    if (currentPaydayState.paydayDate) {
      saveDismissedPayday(currentPaydayState.paydayDate);
    }
    setDiscoMode(false);
  }

  function applyPaydayState(state) {
    currentPaydayState = {
      isPayday: Boolean(state && state.isPayday),
      paydayDate: (state && state.paydayDate) || '',
      dangerDay: (state && state.dangerDay) || '25th'
    };

    var slot = document.getElementById('disco-header-slot');
    if (slot) {
      slot.setAttribute('data-is-payday', currentPaydayState.isPayday ? 'true' : 'false');
      if (currentPaydayState.paydayDate) {
        slot.setAttribute('data-payday-date', currentPaydayState.paydayDate);
      }
      slot.setAttribute('data-danger-day', currentPaydayState.dangerDay);
    }

    var dismissedPayday = getDismissedPayday();
    var active = shouldActivateDiscoState(
      currentPaydayState,
      typeof window !== 'undefined' ? window.location.search : '',
      dismissedPayday
    );
    setDiscoMode(active);
  }

  function init() {
    var slot = document.getElementById('disco-header-slot');
    if (!slot) return;

    // Bind tap/click and keyboard dismissal (persists until next payday)
    slot.addEventListener('click', function () {
      dismissDiscoUntilNextPayday();
    });
    slot.addEventListener('keydown', function (e) {
      if (e.key === 'Enter' || e.key === ' ') {
        e.preventDefault();
        dismissDiscoUntilNextPayday();
      }
    });

    document.addEventListener('visibilitychange', function () {
      if (document.hidden) {
        if (isRunning && animFrameId) {
          cancelAnimationFrame(animFrameId);
          animFrameId = null;
        }
      } else if (isRunning && !animFrameId) {
        animFrameId = requestAnimationFrame(loop);
      }
    });

    // If DOM attributes were pre-populated, apply immediately; otherwise check ?disco=true
    // immediately and hydrate live payday status from /api/user/accessStatus.
    var attrPayday = slot.getAttribute('data-is-payday');
    if (attrPayday !== null) {
      applyPaydayState({
        isPayday: attrPayday === 'true',
        paydayDate: slot.getAttribute('data-payday-date') || '',
        dangerDay: slot.getAttribute('data-danger-day') || '25th'
      });
      return;
    }

    var params = new URLSearchParams(window.location.search);
    if (params.get('disco') === 'true') {
      setDiscoMode(true);
    }

    var isOffline =
      (typeof navigator !== 'undefined' && navigator.onLine === false) ||
      (document.body && document.body.classList.contains('is-offline'));

    if (typeof fetch === 'function' && !isOffline) {
      fetch('/api/user/accessStatus', { credentials: 'same-origin' })
        .then(function (r) {
          if (!r.ok) return null;
          return r.json();
        })
        .then(function (data) {
          if (!data || !data.authenticated) return;
          applyPaydayState({
            isPayday: Boolean(data.isPayday),
            paydayDate: data.paydayDate || '',
            dangerDay: data.dangerDay || '25th'
          });
        })
        .catch(function () {});
    }
  }

  if (typeof module !== 'undefined' && module.exports) {
    module.exports = {
      DISMISSED_PAYDAY_KEY: DISMISSED_PAYDAY_KEY,
      shouldActivateDiscoState: shouldActivateDiscoState,
      getDismissedPayday: getDismissedPayday,
      saveDismissedPayday: saveDismissedPayday
    };
  }

  if (typeof document !== 'undefined') {
    if (document.readyState === 'loading') {
      document.addEventListener('DOMContentLoaded', init);
    } else {
      init();
    }
  }
})();
