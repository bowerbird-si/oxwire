<?php

namespace OxwireOracle;

final class UploadMiddleware
{
    public function handle($request, \Closure $next)
    {
        $response = $next($request);
        $response->headers->set('X-Fixture-Upload', 'custom');

        return $response;
    }
}
