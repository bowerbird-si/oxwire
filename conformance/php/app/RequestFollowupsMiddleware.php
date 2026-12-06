<?php

namespace OxwireOracle;

use Closure;
use Illuminate\Http\Request;

final class RequestFollowupsMiddleware
{
    public function handle(Request $request, Closure $next, string $kind)
    {
        if ($kind === 'update') {
            abort_unless($request->route('tenant') === 'orchard', 403);
            return $next($request)->header('x-fixture-update-route', 'custom');
        }

        config(['livewire.csp_safe' => $request->cookie('fixture_bundle') === 'csp']);
        $response = $next($request);
        $response->headers->set('x-fixture-script-route', 'custom');
        return $response;
    }
}
