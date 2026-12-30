<?php

declare(strict_types=1);

// Enumerate declarations without booting a Laravel application.
$classes = [];
foreach (['webonyx/graphql-php', 'rebing/graphql-laravel'] as $package) {
    $root = __DIR__ . '/php/vendor/' . $package . '/src';
    foreach (new RecursiveIteratorIterator(new RecursiveDirectoryIterator($root)) as $path) {
        if ($path->getExtension() !== 'php') {
            continue;
        }
        $namespace = '';
        $class = null;
        $depth = 0;
        $private = false;
        $pending = null;
        foreach (PhpToken::tokenize(file_get_contents($path->getPathname())) as $token) {
            if ($token->isIgnorable()) {
                continue;
            }
            if ($token->is(['{', T_CURLY_OPEN, T_DOLLAR_OPEN_CURLY_BRACES])) {
                ++$depth;
            } elseif ($token->is('}')) {
                if (--$depth === 0) {
                    $class = null;
                }
                $private = false;
            } elseif ($token->is(';')) {
                $private = false;
            } elseif ($depth === 0 && $token->is(T_NAMESPACE)) {
                $pending = 'namespace';
            } elseif ($pending === 'namespace') {
                $namespace = $token->text;
                $pending = null;
            } elseif ($namespace !== '' && $depth === 0 && $token->is([T_CLASS, T_INTERFACE, T_TRAIT, T_ENUM])) {
                $pending = 'class';
            } elseif ($pending === 'class' && $token->is(T_STRING)) {
                $class = $namespace . '\\' . $token->text;
                $classes[$class] = [];
                $pending = null;
            } elseif ($depth === 1 && $token->is([T_PRIVATE, T_PROTECTED])) {
                $private = true;
            } elseif ($depth === 1 && $token->is(T_FUNCTION)) {
                $pending = $private ? null : 'method';
                $private = false;
            } elseif ($class && $pending === 'method' && $token->is(T_STRING)) {
                $classes[$class][] = $token->text;
                $pending = null;
            }
        }
    }
}
ksort($classes);
foreach ($classes as $class => $methods) {
    echo $class, "\t", implode(',', $methods), "\n";
}
