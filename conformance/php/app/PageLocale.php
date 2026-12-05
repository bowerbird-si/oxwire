<?php

namespace OxwireOracle;

use Closure;
use Illuminate\Http\Request;

final class PageLocale
{
    public function handle(Request $request, Closure $next)
    {
        app()->setLocale('nl');
        $csp = $request->query('bundle') === 'csp';
        config(['livewire.csp_safe' => $csp]);
        $response = $next($request);
        return $csp
            ? $response->header('Content-Security-Policy', "script-src 'self'; object-src 'none'; base-uri 'none'")
            : $response;
    }
}
