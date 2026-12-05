<?php

namespace OxwireOracle;

use Closure;
use Illuminate\Http\Request;

final class PageContextMiddleware
{
    public function handle(Request $request, Closure $next, string $stage)
    {
        if ($stage === 'update') {
            $request->session()->put('fixture.route-trace', 'update');
            return $next($request)->header('x-fixture-update-route', 'custom');
        }

        if ($request->hasHeader('X-Livewire')) {
            $trace = $request->session()->get('fixture.route-trace', '');
            $suffix = $stage === 'path'
                ? $request->method().':'.$request->getPathInfo()
                : (is_object($entry = $request->route('entry')) ? $entry->getRouteKey() : $entry);
            $request->session()->put('fixture.route-trace', "$trace:$suffix");
        }

        return $next($request);
    }
}
