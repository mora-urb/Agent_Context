# IC7602 — Proyecto 2

## Componentes
| Componente | Tecnología | Deploy |
|---|---|---|
| DNS Interceptor | Rust | Kubernetes (Helm) |
| Zonal Cache | Rust | Kubernetes (Helm) |
| REST API | Java | Kubernetes (Helm) |
| Apache Server | Apache | Kubernetes (Helm) |
| Node.js API | Node.js | Vercel |
| UI | React + Vite | Vercel |

## Requisitos
- minikube >= 1.32
- kubectl >= 1.29
- Helm >= 3.14
- Rust >= 1.77
- Java >= 21
- Node.js >= 20

## Levantar el stack completo
```bash
minikube start
helm install p2 ./helm/umbrella
```

## Ejecutar pruebas
```bash
# Rust
cd dns-interceptor && cargo test
cd zonal-cache && cargo test

# Java
cd rest-api-java && ./mvnw test
```
