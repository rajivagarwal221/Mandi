# pgvector's official image (current Debian) plus PostGIS from the PostgreSQL apt repo.
# postgis/postgis:17-3.5 was tried first: it is built on Debian bullseye, whose
# PostgreSQL apt repo has been retired, so pgvector could not be installed on it.
FROM pgvector/pgvector:pg17
RUN apt-get update \
 && apt-get install -y --no-install-recommends postgresql-17-postgis-3 \
 && rm -rf /var/lib/apt/lists/*
