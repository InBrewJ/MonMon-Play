(function() {
    'use strict';

    var MONTHS_SHORT = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];

    function pad2(n) {
        return n < 10 ? '0' + n : String(n);
    }

    function daysInMonth(year, month) {
        if (month === 4 || month === 6 || month === 9 || month === 11) {
            return 30;
        }
        if (month === 2) {
            if ((year % 4 === 0 && year % 100 !== 0) || (year % 400 === 0)) {
                return 29;
            }
            return 28;
        }
        return 31;
    }

    function parseIsoParts(dateInput) {
        if (dateInput instanceof Date && !isNaN(dateInput.getTime())) {
            return {
                year: dateInput.getUTCFullYear(),
                month: dateInput.getUTCMonth() + 1,
                day: dateInput.getUTCDate()
            };
        }
        var str = typeof dateInput === 'string' ? dateInput.trim() : '';
        var match = /^(\d{4})-(\d{2})-(\d{2})$/.exec(str);
        if (match) {
            return {
                year: parseInt(match[1], 10),
                month: parseInt(match[2], 10),
                day: parseInt(match[3], 10)
            };
        }
        var now = new Date();
        return {
            year: now.getUTCFullYear(),
            month: now.getUTCMonth() + 1,
            day: now.getUTCDate()
        };
    }

    function formatIsoParts(year, month, day) {
        return String(year) + '-' + pad2(month) + '-' + pad2(day);
    }

    function formatDisplayDate(isoStr) {
        if (!isoStr) return '';
        var p = parseIsoParts(isoStr);
        var monthLabel = MONTHS_SHORT[p.month - 1] || '';
        return String(p.day) + ' ' + monthLabel + ' ' + String(p.year);
    }

    function addMonthsClamped(dateInput, months) {
        var parts = parseIsoParts(dateInput);
        var delta = (typeof months === 'number' && isFinite(months)) ? Math.trunc(months) : 0;
        var totalMonths = parts.year * 12 + (parts.month - 1) + delta;
        var newYear = Math.floor(totalMonths / 12);
        var newMonth = ((totalMonths % 12) + 12) % 12 + 1;
        var dim = daysInMonth(newYear, newMonth);
        var newDay = Math.min(parts.day, dim);
        return formatIsoParts(newYear, newMonth, newDay);
    }

    function addDaysIso(isoStr, days) {
        var p = parseIsoParts(isoStr);
        var d = new Date(Date.UTC(p.year, p.month - 1, p.day + days));
        return formatIsoParts(d.getUTCFullYear(), d.getUTCMonth() + 1, d.getUTCDate());
    }

    function diffDaysIso(startIso, endIso) {
        var s = parseIsoParts(startIso);
        var e = parseIsoParts(endIso);
        var msStart = Date.UTC(s.year, s.month - 1, s.day);
        var msEnd = Date.UTC(e.year, e.month - 1, e.day);
        return Math.round((msEnd - msStart) / 86400000);
    }

    function toIntPence(raw) {
        if (raw === null || raw === undefined || raw === '') return 0;
        var n = typeof raw === 'number' ? raw : parseInt(String(raw).trim(), 10);
        if (!isFinite(n)) return 0;
        return Math.round(n);
    }

    function formatPoundsFromPence(pence) {
        var n = (typeof pence === 'number' && isFinite(pence)) ? Math.round(pence) : 0;
        if (n === 0) return '£0.00';
        var sign = n < 0 ? '-' : '';
        return sign + '£' + (Math.abs(n) / 100).toFixed(2);
    }

    function formatMilestoneLabel(extraNeededPence, targetMonths) {
        var unit = targetMonths === 1 ? 'month' : 'months';
        return formatPoundsFromPence(extraNeededPence) + ' more for ' + String(targetMonths) + ' ' + unit;
    }

    function computeMilestones(potPence, burnPence, baseMonths) {
        if (burnPence <= 0) return [];
        var m1 = baseMonths + 1;
        var m2 = baseMonths + 2;
        var extra1 = Math.max(0, (m1 * burnPence) - potPence);
        var extra2 = Math.max(0, (m2 * burnPence) - potPence);
        return [
            { targetMonths: m1, extraNeededPence: extra1, label: formatMilestoneLabel(extra1, m1) },
            { targetMonths: m2, extraNeededPence: extra2, label: formatMilestoneLabel(extra2, m2) }
        ];
    }

    function computeRunway(potPence, burnPence, todayIso) {
        var pot = Math.max(0, toIntPence(potPence));
        var burn = Math.max(0, toIntPence(burnPence));
        var todayParts = parseIsoParts(todayIso);
        var todayStr = formatIsoParts(todayParts.year, todayParts.month, todayParts.day);

        if (burn <= 0) {
            return {
                status: 'no_burn',
                potPence: pot,
                monthlyBurnPence: 0,
                fullMonths: 0,
                remDays: 0,
                decimalMonths: '0.0',
                estimatedRunoutDate: null,
                milestones: []
            };
        }

        if (pot <= 0) {
            return {
                status: 'depleted',
                potPence: 0,
                monthlyBurnPence: burn,
                fullMonths: 0,
                remDays: 0,
                decimalMonths: '0.0',
                estimatedRunoutDate: null,
                milestones: computeMilestones(0, burn, 0)
            };
        }

        var fullMonths = Math.floor(pot / burn);
        var remPence = pot % burn;
        var anchorDate = addMonthsClamped(todayStr, fullMonths);
        var nextMonthDate = addMonthsClamped(anchorDate, 1);
        var daysInPartialMonth = Math.max(1, diffDaysIso(anchorDate, nextMonthDate));
        var remDays = Math.floor((remPence * daysInPartialMonth) / burn);
        var estimatedRunoutDate = addDaysIso(anchorDate, remDays);
        var decimalMonths = (pot / burn).toFixed(1);

        return {
            status: 'ok',
            potPence: pot,
            monthlyBurnPence: burn,
            fullMonths: fullMonths,
            remDays: remDays,
            decimalMonths: decimalMonths,
            estimatedRunoutDate: estimatedRunoutDate,
            milestones: computeMilestones(pot, burn, fullMonths)
        };
    }

    function initSavingsOnlyPage() {
        var selectEl = document.getElementById('savings-only-plan-select');
        if (!selectEl) return;

        var monthsDaysEl = document.getElementById('runway-months-days');
        var decimalMonthsEl = document.getElementById('runway-decimal-months');
        var endDateEl = document.getElementById('runway-end-date');
        var milestonesWrapEl = document.getElementById('runway-milestones');
        var milestone1El = document.getElementById('runway-milestone-1-text');
        var milestone2El = document.getElementById('runway-milestone-2-text');
        var burnPlanEl = document.getElementById('burn-spending-plan');
        var burnTotalEl = document.getElementById('burn-monthly-total');

        function getSelectedPlanPence() {
            var options = selectEl.options || [];
            var idx = typeof selectEl.selectedIndex === 'number' ? selectEl.selectedIndex : -1;
            var opt = (idx >= 0 && idx < options.length) ? options[idx] : null;
            if (!opt && selectEl.value && options.length) {
                for (var i = 0; i < options.length; i++) {
                    if (options[i].value === selectEl.value) {
                        opt = options[i];
                        break;
                    }
                }
            }
            if (!opt || typeof opt.getAttribute !== 'function') return 0;
            return Math.max(0, toIntPence(opt.getAttribute('data-plan-pence')));
        }

        function updateFromSelection() {
            var potPence = Math.max(0, toIntPence(selectEl.getAttribute('data-pot-pence')));
            var outgoingsPence = Math.max(0, toIntPence(selectEl.getAttribute('data-outgoings-pence')));
            var reservePence = Math.max(0, toIntPence(selectEl.getAttribute('data-reserve-pence')));
            var todayIso = selectEl.getAttribute('data-today') || '';
            var planPence = getSelectedPlanPence();
            var totalBurnPence = planPence + outgoingsPence + reservePence;

            if (burnPlanEl) {
                burnPlanEl.textContent = formatPoundsFromPence(planPence);
            }
            if (burnTotalEl) {
                burnTotalEl.textContent = formatPoundsFromPence(totalBurnPence);
            }

            var proj = computeRunway(potPence, totalBurnPence, todayIso);
            if (proj.status === 'ok') {
                if (monthsDaysEl) {
                    monthsDaysEl.textContent =
                        proj.fullMonths + ' ' + (proj.fullMonths === 1 ? 'month' : 'months') + ', ' +
                        proj.remDays + ' ' + (proj.remDays === 1 ? 'day' : 'days');
                }
                if (decimalMonthsEl) {
                    decimalMonthsEl.textContent = proj.decimalMonths + ' months';
                }
                if (endDateEl) {
                    endDateEl.textContent = 'Est. until ' + formatDisplayDate(proj.estimatedRunoutDate);
                }
            } else if (proj.status === 'depleted') {
                if (monthsDaysEl) monthsDaysEl.textContent = '0 months, 0 days';
                if (decimalMonthsEl) decimalMonthsEl.textContent = '0.0 months';
                if (endDateEl) endDateEl.textContent = 'Pot depleted';
            } else {
                if (monthsDaysEl) monthsDaysEl.textContent = 'No monthly burn';
                if (decimalMonthsEl) decimalMonthsEl.textContent = '0.0 months';
                if (endDateEl) endDateEl.textContent = 'No estimated runout date';
            }

            if (milestonesWrapEl) {
                if (proj.milestones && proj.milestones.length === 2) {
                    if (milestonesWrapEl.style) milestonesWrapEl.style.display = 'flex';
                    if (milestone1El) milestone1El.textContent = proj.milestones[0].label;
                    if (milestone2El) milestone2El.textContent = proj.milestones[1].label;
                } else {
                    if (milestonesWrapEl.style) milestonesWrapEl.style.display = 'none';
                    if (milestone1El) milestone1El.textContent = '';
                    if (milestone2El) milestone2El.textContent = '';
                }
            }
        }

        if (!selectEl.__monmonSavingsOnlyBound) {
            selectEl.__monmonSavingsOnlyBound = true;
            selectEl.addEventListener('change', updateFromSelection);
        }

        updateFromSelection();
    }

    window.MonMonSavingsOnly = {
        addMonthsClamped: addMonthsClamped,
        computeRunway: computeRunway,
        formatPoundsFromPence: formatPoundsFromPence,
        initSavingsOnlyPage: initSavingsOnlyPage
    };

    if (typeof document !== 'undefined') {
        if (document.readyState === 'loading') {
            document.addEventListener('DOMContentLoaded', initSavingsOnlyPage);
        } else {
            initSavingsOnlyPage();
        }
    }
})();
