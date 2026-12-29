---
title: Home
template: home.html
hide: [navigation, toc]
home:
  text: See what your Swarm is really doing
  tagline: "Prometheus exporter for Docker Swarm: see what each service should be running, what it is running, and how its tasks, updates and nodes are doing."
  logo: assets/icon.svg
  actions:
    - { text: Get started, link: getting-started/, primary: true }
    - { text: GitHub, link: https://github.com/leinardi/swarm-scheduler-exporter }
---

<div class="rdt-showcase" markdown>

## Your whole Swarm, in Prometheus

One service is three replicas short, another is mid-update, and a worker is down. You see it all in
one place.

| In your Swarm | Metric | Value |
| --- | --- | --- |
| `web api` should run | `swarm_service_desired_replicas` | 5 |
| `web api` is running | `swarm_service_running_replicas` | 2 |
| `web agent` is updating | `swarm_service_update_state_info` | 1 |
| Workers drained | `swarm_cluster_nodes_by_state` | 1 |
| Workers down | `swarm_cluster_nodes_by_state` | 1 |

</div>

## Find out why, not only that

- **Stuck tasks:** see how many tasks of each service are pending, preparing, running or failed.
- **Rollouts and rollbacks:** follow each update as it runs, pauses or rolls back, with its start and
  end times.
- **Node trouble:** spot nodes that are down, drained or paused, and managers that are unreachable.
  Tasks left behind on a dead node don't inflate your counts.
- **Your own labels:** put service labels such as `team` on the metrics, and send each alert to the
  right people.
- **Containers outside Swarm:** switch on state, health and exit codes for Compose and standalone
  containers too.

[Browse all the metrics](metrics.md)

## Alerts that know a problem from a plan

Compare what is running with what your nodes can take. A drained node or a one-shot service between
runs is no longer an alarm.

```promql
swarm_service_running_replicas < on(stack,service,service_mode,display_name) swarm_service_schedulable_replicas
```

For services with more replicas than eligible nodes, alert on `swarm_service_at_desired` instead.
Add the [example rules](alerts.md) for rollbacks, unhealthy containers and dead nodes: a service
pinned to a dead node won't trip the alert above.

## Your Docker socket stays out of its hands

The exporter only reads from Docker. In the recommended stack it never touches the socket: a proxy
stands in between and refuses every write. Logs and service specs, environment variables included,
stay readable through the proxy: [see what it allows](deployment.md#behind-a-socket-proxy-recommended).

## Up and running in three commands

Run them on a manager node, with Docker Engine 19.03 or later in Swarm mode and IPsec ESP (IP
protocol 50) allowed between the nodes:

<div class="rdt-install" markdown>

```bash
git clone https://github.com/leinardi/swarm-scheduler-exporter.git
cd swarm-scheduler-exporter/deployments/docker
docker stack deploy -c docker-compose.socket-proxy.yaml monitoring
```

</div>

Then [point Prometheus at port 8888](getting-started.md#scrape-it-with-prometheus). The endpoint has
no authentication, so keep it on your internal network.
