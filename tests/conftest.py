"""Hermetic-tier fixtures.

Rules this file encodes (house convention):
  * every test gets a throwaway database in tmp_path — never the live data dir
  * config for tests is passed explicitly (path or dict), never read from the
    repo-root config file, so a live deployment can never be under test
  * no network in this tier; anything that talks upstream is monkeypatched
"""
import pytest

# TODO(project): import your package here
# from <pkg>.db import connect, init_db
# from <pkg>.web import create_app


@pytest.fixture()
def db_path(tmp_path):
    return str(tmp_path / "test.sqlite")


@pytest.fixture()
def conn(db_path):
    # c = connect(db_path); init_db(c); yield c; c.close()
    raise NotImplementedError("wire this to your db module")


@pytest.fixture()
def app(tmp_path):
    # return create_app(config_path=tmp_path / "config.yaml", db_path=str(tmp_path / "app.sqlite"))
    raise NotImplementedError("wire this to your create_app")


@pytest.fixture()
def client(app):
    return app.test_client()
