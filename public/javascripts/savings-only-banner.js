/**
 * MonMon Persistent "Living off Savings" Runway Banner Controller
 * Plain JavaScript (Zero CoffeeScript).
 */
(function () {
    'use strict';

    var CACHE_PREFIX = 'monmon_los_status_';
    var BODY_ACTIVE_CLASS = 'living-off-savings-mode';
    var STATUS_ENDPOINT = '/api/savingsOnly/status';

    function getSessionStorage() {
        try {
            return typeof sessionStorage !== 'undefined' ? sessionStorage : null;
        } catch (_e) {
            return null;
        }
    }

    function getCookieValue(name) {
        try {
            if (typeof document === 'undefined' || !document.cookie) return '';
            var prefix = name + '=';
            var parts = document.cookie.split(';');
            for (var i = 0; i < parts.length; i++) {
                var c = parts[i].trim();
                if (c.indexOf(prefix) === 0) {
                    var raw = c.substring(prefix.length).trim();
                    try {
                        return decodeURIComponent(raw);
                    } catch (_err) {
                        return raw;
                    }
                }
            }
        } catch (_e) {}
        return '';
    }

    function getCurrentUserId() {
        var uid = getCookieValue('user_id');
        if (uid) return uid;
        var sessionVal = getCookieValue('monmon_session');
        if (sessionVal && sessionVal !== 'authenticated') {
            return sessionVal;
        }
        return '';
    }

    function isTimeTravelActive() {
        var tt = getCookieValue('monmon_time_travel');
        if (tt && tt !== 'false' && tt !== '0') {
            return true;
        }
        try {
            if (
                typeof document !== 'undefined' &&
                document.body &&
                document.body.classList &&
                document.body.classList.contains('in-time-travel')
            ) {
                return true;
            }
        } catch (_e) {}
        return false;
    }

    function isOffline() {
        try {
            if (typeof window !== 'undefined' && typeof window.monmonIsOffline === 'function' && window.monmonIsOffline()) {
                return true;
            }
            if (
                typeof document !== 'undefined' &&
                document.body &&
                document.body.classList &&
                document.body.classList.contains('is-offline')
            ) {
                return true;
            }
            if (typeof navigator !== 'undefined' && navigator.onLine === false) {
                return true;
            }
        } catch (_e) {}
        return false;
    }

    function isUnauthenticatedRoute() {
        try {
            if (typeof window === 'undefined' || !window.location || !window.location.pathname) return false;
            var p = window.location.pathname.toLowerCase();
            return (
                p.indexOf('/login') === 0 ||
                p.indexOf('/signup') === 0 ||
                p.indexOf('/waitinglist') === 0 ||
                p.indexOf('/offline') === 0
            );
        } catch (_e) {
            return false;
        }
    }

    function formatPoundsFromPence(pence) {
        var n = (typeof pence === 'number' && isFinite(pence)) ? Math.round(pence) : 0;
        var sign = n < 0 ? '-' : '';
        var absPence = Math.abs(n);
        var fixed = (absPence / 100).toFixed(2);
        var parts = fixed.split('.');
        parts[0] = parts[0].replace(/\B(?=(\d{3})+(?!\d))/g, ',');
        return sign + '£' + parts[0] + '.' + parts[1];
    }

    function formatRunwayText(state) {
        var status = state && state.status ? String(state.status) : 'ok';
        if (status === 'depleted') {
            return 'Pot depleted';
        }
        if (status === 'no_burn') {
            return 'No monthly burn configured';
        }
        var fullMonths = (state && typeof state.fullMonths === 'number' && isFinite(state.fullMonths))
            ? Math.max(0, Math.floor(state.fullMonths))
            : 0;
        var remDays = (state && typeof state.remDays === 'number' && isFinite(state.remDays))
            ? Math.max(0, Math.floor(state.remDays))
            : 0;
        var monthWord = fullMonths === 1 ? 'month' : 'months';
        var dayWord = remDays === 1 ? 'day' : 'days';
        return fullMonths + ' ' + monthWord + ', ' + remDays + ' ' + dayWord + ' remaining';
    }

    function formatSummaryText(state) {
        var potPence = state ? state.potPence : 0;
        var burnPence = state ? state.monthlyBurnPence : 0;
        return formatPoundsFromPence(potPence) + ' pot \u00b7 ' + formatPoundsFromPence(burnPence) + '/mo';
    }

    function removeCacheForUser(uid) {
        if (!uid) return;
        var storage = getSessionStorage();
        if (!storage) return;
        try {
            storage.removeItem(CACHE_PREFIX + uid);
        } catch (_e) {}
    }

    function readCachedState(uid) {
        if (!uid) return null;
        var storage = getSessionStorage();
        if (!storage) return null;
        try {
            var raw = storage.getItem(CACHE_PREFIX + uid);
            if (!raw) return null;
            var parsed = JSON.parse(raw);
            if (!parsed || typeof parsed !== 'object') return null;
            if (parsed.userId && String(parsed.userId) !== uid) {
                return null;
            }
            return parsed;
        } catch (_e) {
            return null;
        }
    }

    function writeCachedState(uid, state) {
        if (!uid || !state) return;
        var storage = getSessionStorage();
        if (!storage) return;
        try {
            storage.setItem(CACHE_PREFIX + uid, JSON.stringify(state));
        } catch (_e) {}
    }

    function clearCache() {
        var storage = getSessionStorage();
        if (!storage) return;
        try {
            var keysToRemove = [];
            if (typeof storage.length === 'number' && typeof storage.key === 'function') {
                for (var i = 0; i < storage.length; i++) {
                    var k = storage.key(i);
                    if (k && k.indexOf(CACHE_PREFIX) === 0) {
                        keysToRemove.push(k);
                    }
                }
            } else if (storage._map && typeof storage._map.forEach === 'function') {
                storage._map.forEach(function (_v, key) {
                    if (key && String(key).indexOf(CACHE_PREFIX) === 0) {
                        keysToRemove.push(String(key));
                    }
                });
            } else {
                var keys = Object.keys(storage);
                for (var j = 0; j < keys.length; j++) {
                    if (keys[j].indexOf(CACHE_PREFIX) === 0) {
                        keysToRemove.push(keys[j]);
                    }
                }
            }
            for (var r = 0; r < keysToRemove.length; r++) {
                storage.removeItem(keysToRemove[r]);
            }
        } catch (_e) {}
    }

    function hideBannerAndClearBodyClass() {
        if (typeof document === 'undefined') return;
        var banner = document.getElementById('monmon-living-off-savings-banner');
        if (banner && banner.style) {
            banner.style.display = 'none';
        }
        if (document.body && document.body.classList) {
            document.body.classList.remove(BODY_ACTIVE_CLASS);
        }
    }

    function applyBannerState(state, options) {
        var opts = options || {};
        if (typeof document === 'undefined') return false;

        if (isTimeTravelActive()) {
            hideBannerAndClearBodyClass();
            return false;
        }

        var cookieUid = getCurrentUserId();
        if (!state || !state.enabled || state.authenticated === false) {
            hideBannerAndClearBodyClass();
            if (!opts.preserveCache) {
                if (state && state.userId) {
                    removeCacheForUser(String(state.userId));
                }
                if (cookieUid) {
                    removeCacheForUser(cookieUid);
                }
            }
            return false;
        }

        if (cookieUid && state.userId && String(state.userId) !== cookieUid) {
            hideBannerAndClearBodyClass();
            return false;
        }

        var banner = document.getElementById('monmon-living-off-savings-banner');
        var runwayEl = document.getElementById('los-banner-runway');
        var summaryEl = document.getElementById('los-banner-summary');

        if (runwayEl) {
            runwayEl.textContent = formatRunwayText(state);
        }
        if (summaryEl) {
            summaryEl.textContent = formatSummaryText(state);
        }
        if (banner && banner.style) {
            banner.style.display = 'block';
        }
        if (document.body && document.body.classList) {
            document.body.classList.add(BODY_ACTIVE_CLASS);
        }
        return true;
    }

    function refreshBanner() {
        if (typeof document === 'undefined') {
            return Promise.resolve(false);
        }
        var banner = document.getElementById('monmon-living-off-savings-banner');
        if (!banner || isUnauthenticatedRoute()) {
            return Promise.resolve(false);
        }

        if (isTimeTravelActive()) {
            applyBannerState(null, { preserveCache: true });
            return Promise.resolve(false);
        }

        var cookieUid = getCurrentUserId();
        var cached = readCachedState(cookieUid);
        var hasCachedActive = Boolean(cached && cached.enabled);
        if (hasCachedActive) {
            applyBannerState(cached);
        }

        if (isOffline()) {
            return Promise.resolve(hasCachedActive);
        }

        var doFetch = typeof fetch === 'function'
            ? fetch
            : (typeof window !== 'undefined' && typeof window.fetch === 'function' ? window.fetch : null);
        if (!doFetch) {
            return Promise.resolve(hasCachedActive);
        }

        return doFetch(STATUS_ENDPOINT, {
            cache: 'no-store',
            credentials: 'same-origin'
        })
            .then(function (res) {
                if (!res || !res.ok) {
                    throw new Error('Failed to fetch savingsOnly status');
                }
                return res.json();
            })
            .then(function (data) {
                if (isTimeTravelActive()) {
                    applyBannerState(null, { preserveCache: true });
                    return false;
                }
                if (!data || data.authenticated === false || !data.enabled) {
                    applyBannerState(data || { enabled: false, userId: cookieUid });
                    return false;
                }
                if (cookieUid && data.userId && String(data.userId) !== cookieUid) {
                    return false;
                }
                var cacheUid = cookieUid || (data.userId ? String(data.userId) : '');
                if (cacheUid) {
                    writeCachedState(cacheUid, data);
                }
                return applyBannerState(data);
            })
            .catch(function () {
                return hasCachedActive;
            });
    }

    function initBanner() {
        refreshBanner();
    }

    if (typeof window !== 'undefined') {
        window.MonMonLivingOffSavingsBanner = {
            applyBannerState: applyBannerState,
            clearCache: clearCache,
            refreshBanner: refreshBanner
        };

        if (typeof window.addEventListener === 'function') {
            window.addEventListener('monmon:offline-change', function (e) {
                if (e && e.detail && e.detail.offline === false) {
                    refreshBanner();
                }
            });
            window.addEventListener('pageshow', function (e) {
                if (e && e.persisted) {
                    refreshBanner();
                }
            });
        }
    }

    if (typeof document !== 'undefined') {
        if (document.readyState === 'loading' && typeof document.addEventListener === 'function') {
            document.addEventListener('DOMContentLoaded', initBanner);
        } else {
            initBanner();
        }
    }
})();
