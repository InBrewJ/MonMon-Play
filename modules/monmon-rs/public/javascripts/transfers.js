(function () {
    'use strict';

    var STORAGE_PREFIX = 'monmon_payday_transfer_done_';

    function getCardId(windowType, itemId) {
        if (windowType === 'next') return 'card-' + itemId;
        return 'card-' + windowType + '-' + itemId;
    }

    function getContainerId(windowType) {
        return 'transfer-cards-container-' + windowType;
    }

    window.switchWindowTab = function (tab) {
        var tabs = ['next', 'upcoming', 'last'];
        var targetPanel = document.getElementById('panel-' + tab);
        if (!targetPanel) {
            tab = 'next';
        }

        tabs.forEach(function (t) {
            var panel = document.getElementById('panel-' + t);
            var btn = document.getElementById('tab-btn-' + t);
            if (panel) panel.style.display = (t === tab) ? 'block' : 'none';
            if (btn) {
                if (t === tab) btn.classList.add('active');
                else btn.classList.remove('active');
            }
        });

        try {
            var url = new URL(window.location.href);
            url.searchParams.set('tab', tab);
            window.history.replaceState({}, '', url.toString());
        } catch (e) {}
    };

    window.toggleBreakdown = function (breakdownId) {
        var el = document.getElementById('breakdown-' + breakdownId);
        var icon = document.getElementById('icon-' + breakdownId);
        if (!el) return;
        if (el.style.display === 'none' || !el.style.display) {
            el.style.display = 'block';
            if (icon) {
                icon.classList.remove('fa-chevron-down');
                icon.classList.add('fa-chevron-up');
            }
        } else {
            el.style.display = 'none';
            if (icon) {
                icon.classList.remove('fa-chevron-up');
                icon.classList.add('fa-chevron-down');
            }
        }
    };

    window.copyTransferAmount = function (amountStr, btn) {
        if (!navigator.clipboard) {
            var fallback = document.createElement('textarea');
            fallback.value = amountStr;
            document.body.appendChild(fallback);
            fallback.select();
            document.execCommand('copy');
            document.body.removeChild(fallback);
            showCopiedFeedback(btn);
            return;
        }

        navigator.clipboard.writeText(amountStr)
            .then(function () {
                showCopiedFeedback(btn);
            })
            .catch(function (err) {
                console.warn('Could not copy to clipboard:', err);
            });
    };

    function showCopiedFeedback(btn) {
        if (!btn) return;
        var originalHtml = btn.innerHTML;
        btn.innerHTML = '<i class="fas fa-check" style="color: #10b981;"></i> Copied!';
        btn.style.borderColor = '#10b981';
        setTimeout(function () {
            btn.innerHTML = originalHtml;
            btn.style.borderColor = '';
        }, 1800);
    }

    window.toggleTransferDone = function (windowType, itemId) {
        var chk = document.getElementById('chk-' + windowType + '-' + itemId);
        var cardId = getCardId(windowType, itemId);
        var card = document.getElementById(cardId);
        if (!chk) return;

        var key = STORAGE_PREFIX + windowType + '_' + itemId;
        try {
            if (chk.checked) {
                localStorage.setItem(key, 'true');
                if (card) card.classList.add('is-done');
            } else {
                localStorage.removeItem(key);
                if (card) card.classList.remove('is-done');
            }
        } catch (e) {
            if (chk.checked) {
                if (card) card.classList.add('is-done');
            } else {
                if (card) card.classList.remove('is-done');
            }
        }
        updateCheckedSummary(windowType);
    };

    window.clearAllChecks = function (windowType) {
        var prefix = STORAGE_PREFIX + windowType + '_';
        try {
            var toRemove = [];
            for (var i = 0; i < localStorage.length; i++) {
                var k = localStorage.key(i);
                if (k && k.indexOf(prefix) === 0) {
                    toRemove.push(k);
                }
            }
            toRemove.forEach(function (k) {
                localStorage.removeItem(k);
            });
        } catch (e) {}

        var containerId = getContainerId(windowType);
        var container = document.getElementById(containerId);
        if (container) {
            var checkboxes = container.querySelectorAll('input[type="checkbox"][id^="chk-"]');
            checkboxes.forEach(function (chk) {
                chk.checked = false;
            });
            var cards = container.querySelectorAll('.transfer-card');
            cards.forEach(function (card) {
                card.classList.remove('is-done');
            });
        }
        updateCheckedSummary(windowType);
    };

    function updateCheckedSummary(windowType) {
        var containerId = getContainerId(windowType);
        var container = document.getElementById(containerId);
        var summaryEl = document.getElementById(windowType + '-checked-summary');
        var clearBtn = document.getElementById(windowType + '-clear-btn');
        if (!container) return;

        var checkboxes = container.querySelectorAll('input[type="checkbox"][id^="chk-"]');
        var total = checkboxes.length;
        var checkedCount = 0;
        checkboxes.forEach(function (chk) {
            if (chk.checked) checkedCount++;
        });

        if (summaryEl) {
            if (total === 0) {
                summaryEl.textContent = '';
                summaryEl.style.display = 'none';
            } else if (checkedCount === total) {
                summaryEl.innerHTML = '<i class="fas fa-check-double"></i> All ' + total + ' completed';
                summaryEl.style.display = 'inline-block';
            } else if (checkedCount > 0) {
                summaryEl.innerHTML = '<i class="fas fa-check"></i> ' + checkedCount + ' of ' + total + ' completed';
                summaryEl.style.display = 'inline-block';
            } else {
                summaryEl.textContent = '';
                summaryEl.style.display = 'none';
            }
        }

        if (clearBtn) {
            clearBtn.style.display = checkedCount > 0 ? 'inline-flex' : 'none';
        }
    }

    function initCardClickHandlers() {
        var cards = document.querySelectorAll('.transfer-card');
        cards.forEach(function (card) {
            // Prevent duplicate bindings
            if (card.dataset.hasClickListener) return;
            card.dataset.hasClickListener = 'true';

            card.addEventListener('click', function (e) {
                // If clicked inside interactive controls (buttons, links, form inputs, labels, tables), don't intercept
                if (e.target.closest('button') || e.target.closest('a') || e.target.closest('input') || e.target.closest('label') || e.target.closest('table') || e.target.closest('.breakdown-toggle-btn')) {
                    return;
                }
                var windowType = card.getAttribute('data-window');
                var itemId = card.getAttribute('data-item-id');
                if (windowType && itemId) {
                    var chk = document.getElementById('chk-' + windowType + '-' + itemId);
                    if (chk) {
                        chk.checked = !chk.checked;
                        window.toggleTransferDone(windowType, itemId);
                    }
                }
            });
        });
    }

    function restoreCheckboxStates() {
        var checkboxes = document.querySelectorAll('input[type="checkbox"][id^="chk-"]');
        checkboxes.forEach(function (chk) {
            var parts = chk.id.split('-'); // chk, windowType, itemId...
            if (parts.length >= 3) {
                var windowType = parts[1];
                var itemId = parts.slice(2).join('-');
                var key = STORAGE_PREFIX + windowType + '_' + itemId;
                var isDone = false;
                try {
                    isDone = localStorage.getItem(key) === 'true';
                } catch (e) {}
                chk.checked = isDone;

                var cardId = getCardId(windowType, itemId);
                var card = document.getElementById(cardId);
                if (card && isDone) {
                    card.classList.add('is-done');
                }
            }
        });
    }

    function markOfflineAllowedControls() {
        var selectors = '#tab-btn-next, #tab-btn-upcoming, #tab-btn-last, #next-clear-btn, #upcoming-clear-btn, #last-clear-btn, .btn-clear-checks, .btn-copy-amt, .breakdown-toggle-btn, input[id^="chk-"]';
        document.querySelectorAll(selectors).forEach(function (el) {
            if (typeof el.setAttribute === 'function' && !el.hasAttribute('data-offline-allowed')) {
                el.setAttribute('data-offline-allowed', 'true');
            }
            el.disabled = false;
        });
    }

    function initTransfers() {
        restoreCheckboxStates();
        initCardClickHandlers();
        markOfflineAllowedControls();
        updateCheckedSummary('next');
        updateCheckedSummary('upcoming');
        updateCheckedSummary('last');
    }

    if (document.readyState === 'loading') {
        document.addEventListener('DOMContentLoaded', initTransfers);
    } else {
        initTransfers();
    }

    if (typeof window !== 'undefined' && typeof window.addEventListener === 'function') {
        window.addEventListener('monmon:offline-change', markOfflineAllowedControls);
    }
})();
